#include "window_screens.h"

#include <unistd.h>

#include <memory>

#include "window_plugin_internal.h"

G_DEFINE_AUTOPTR_CLEANUP_FUNC(WindowPlugin, g_object_unref)

namespace {

constexpr char kLogind[] = "org.freedesktop.login1";
constexpr char kGnomeSaver[] = "org.gnome.ScreenSaver";
constexpr char kFreedesktopSaver[] = "org.freedesktop.ScreenSaver";
constexpr auto kProxyFlags = static_cast<GDBusProxyFlags>(
    G_DBUS_PROXY_FLAGS_DO_NOT_AUTO_START |
    G_DBUS_PROXY_FLAGS_GET_INVALIDATED_PROPERTIES);
constexpr auto kSaverFlags = static_cast<GDBusProxyFlags>(
    G_DBUS_PROXY_FLAGS_DO_NOT_AUTO_START |
    G_DBUS_PROXY_FLAGS_DO_NOT_LOAD_PROPERTIES);

struct Reading {
  WindowPlugin* plugin;
  guint revision;

  ~Reading() { g_object_unref(plugin); }
};

void publish(WindowPlugin* self) {
  auto& state = self->screens;
  const bool unseen = state.session_unseen || state.savers[0].active ||
                      state.savers[1].active;
  if (state.unseen == unseen) {
    return;
  }
  state.unseen = unseen;
  window_plugin_emit_event(self, unseen ? "screens-unseen" : "screens-seen");
}

void disconnect_proxy(GDBusProxy** proxy, WindowPlugin* self) {
  if (*proxy) {
    g_signal_handlers_disconnect_by_data(*proxy, self);
    g_clear_object(proxy);
  }
}

bool bool_property(GDBusProxy* proxy, const char* name, bool fallback) {
  g_autoptr(GVariant) value = g_dbus_proxy_get_cached_property(proxy, name);
  return value && g_variant_is_of_type(value, G_VARIANT_TYPE_BOOLEAN)
             ? g_variant_get_boolean(value)
             : fallback;
}

void on_session_state(GDBusProxy* proxy, GVariant*, gchar**, gpointer data) {
  auto* self = WINDOW_PLUGIN(data);
  self->screens.session_unseen = bool_property(proxy, "LockedHint", false) ||
                                 !bool_property(proxy, "Active", true);
  publish(self);
}

void on_session_ready(GObject*, GAsyncResult* result, gpointer data) {
  std::unique_ptr<Reading> reading(static_cast<Reading*>(data));
  auto* self = reading->plugin;
  g_autoptr(GDBusProxy) proxy = g_dbus_proxy_new_finish(result, nullptr);
  if (self->screens.session_revision != reading->revision) {
    return;
  }
  if (!proxy) {
    self->screens.session_unseen = false;
    publish(self);
    return;
  }

  self->screens.session = G_DBUS_PROXY(g_steal_pointer(&proxy));
  g_signal_connect(self->screens.session, "g-properties-changed",
                   G_CALLBACK(on_session_state), self);
  on_session_state(self->screens.session, nullptr, nullptr, self);
}

void on_display_session(GDBusProxy* proxy, GVariant*, gchar**, gpointer data) {
  auto* self = WINDOW_PLUGIN(data);
  auto& state = self->screens;
  g_autoptr(GVariant) display =
      g_dbus_proxy_get_cached_property(proxy, "Display");
  const gchar* path = nullptr;
  if (display && g_variant_is_of_type(display, G_VARIANT_TYPE("(so)"))) {
    const gchar* id;
    g_variant_get(display, "(&s&o)", &id, &path);
    if (!*id) {
      path = nullptr;
    }
  }
  if (g_strcmp0(state.session_path, path) == 0) {
    return;
  }

  g_free(state.session_path);
  state.session_path = g_strdup(path);
  disconnect_proxy(&state.session, self);
  const guint revision = ++state.session_revision;
  if (path == nullptr) {
    state.session_unseen = false;
    publish(self);
    return;
  }

  g_dbus_proxy_new(g_dbus_proxy_get_connection(proxy), kProxyFlags, nullptr,
                   kLogind, path, "org.freedesktop.login1.Session", nullptr,
                   on_session_ready,
                   new Reading{WINDOW_PLUGIN(g_object_ref(self)), revision});
}

void on_logind_owner(GDBusProxy* proxy, GParamSpec*, gpointer data) {
  on_display_session(proxy, nullptr, nullptr, data);
}

void on_user_ready(GObject*, GAsyncResult* result, gpointer data) {
  g_autoptr(WindowPlugin) self = WINDOW_PLUGIN(data);
  auto* proxy = g_dbus_proxy_new_for_bus_finish(result, nullptr);
  if (!proxy) {
    return;
  }
  self->screens.user = proxy;
  g_signal_connect(proxy, "g-properties-changed", G_CALLBACK(on_display_session),
                   self);
  g_signal_connect(proxy, "notify::g-name-owner", G_CALLBACK(on_logind_owner),
                   self);
  on_display_session(proxy, nullptr, nullptr, self);
}

ScreenSaverState& saver_state(WindowPlugin* self, GDBusProxy* proxy) {
  const char* name = g_dbus_proxy_get_name(proxy);
  return self->screens.savers[g_str_equal(name, kGnomeSaver) ? 0 : 1];
}

void update_saver(WindowPlugin* self, GDBusProxy* proxy, GVariant* args) {
  if (!g_variant_is_of_type(args, G_VARIANT_TYPE("(b)"))) {
    return;
  }
  auto& state = saver_state(self, proxy);
  gboolean active;
  g_variant_get(args, "(b)", &active);
  ++state.revision;
  state.active = active;
  publish(self);
}

void on_saver_active(GDBusProxy* proxy, const gchar*, const gchar* signal,
                     GVariant* args, gpointer data) {
  if (g_str_equal(signal, "ActiveChanged")) {
    update_saver(WINDOW_PLUGIN(data), proxy, args);
  }
}

void on_saver_read(GObject* object, GAsyncResult* result, gpointer data) {
  std::unique_ptr<Reading> reading(static_cast<Reading*>(data));
  auto* self = reading->plugin;
  auto* proxy = G_DBUS_PROXY(object);
  g_autoptr(GVariant) reply = g_dbus_proxy_call_finish(proxy, result, nullptr);
  if (reply && saver_state(self, proxy).revision == reading->revision) {
    update_saver(self, proxy, reply);
  }
}

void on_saver_owner(GDBusProxy* proxy, GParamSpec*, gpointer data) {
  auto* self = WINDOW_PLUGIN(data);
  auto& state = saver_state(self, proxy);
  const guint revision = ++state.revision;
  state.active = false;
  publish(self);

  g_autofree gchar* owner = g_dbus_proxy_get_name_owner(proxy);
  if (!owner) {
    return;
  }
  g_dbus_proxy_call(proxy, "GetActive", nullptr, G_DBUS_CALL_FLAGS_NONE, -1,
                    nullptr, on_saver_read,
                    new Reading{WINDOW_PLUGIN(g_object_ref(self)), revision});
}

void on_saver_ready(GObject*, GAsyncResult* result, gpointer data) {
  g_autoptr(WindowPlugin) self = WINDOW_PLUGIN(data);
  auto* proxy = g_dbus_proxy_new_for_bus_finish(result, nullptr);
  if (!proxy) {
    return;
  }
  saver_state(self, proxy).proxy = proxy;
  g_signal_connect(proxy, "g-signal", G_CALLBACK(on_saver_active), self);
  g_signal_connect(proxy, "notify::g-name-owner", G_CALLBACK(on_saver_owner), self);
  on_saver_owner(proxy, nullptr, self);
}

}  // namespace

void window_screens_start(WindowPlugin* self) {
  if (self->screens.started) {
    return;
  }
  self->screens.started = true;

  // A user service runs outside the graphical session it belongs to.
  g_autofree gchar* path =
      g_strdup_printf("/org/freedesktop/login1/user/_%u", getuid());
  g_dbus_proxy_new_for_bus(G_BUS_TYPE_SYSTEM, kProxyFlags, nullptr, kLogind,
                           path, "org.freedesktop.login1.User", nullptr,
                           on_user_ready, g_object_ref(self));
  g_dbus_proxy_new_for_bus(G_BUS_TYPE_SESSION, kSaverFlags, nullptr, kGnomeSaver,
                          "/org/gnome/ScreenSaver", kGnomeSaver, nullptr,
                          on_saver_ready, g_object_ref(self));
  g_dbus_proxy_new_for_bus(G_BUS_TYPE_SESSION, kSaverFlags, nullptr,
                          kFreedesktopSaver, "/ScreenSaver", kFreedesktopSaver,
                          nullptr, on_saver_ready, g_object_ref(self));
}

void window_screens_dispose(WindowPlugin* self) {
  disconnect_proxy(&self->screens.user, self);
  disconnect_proxy(&self->screens.session, self);
  g_clear_pointer(&self->screens.session_path, g_free);
  for (auto& saver : self->screens.savers) {
    disconnect_proxy(&saver.proxy, self);
  }
}
