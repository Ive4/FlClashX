#include "application_icon.h"

#include <gtk/gtk.h>
#include <stdlib.h>
#include <string.h>

namespace {

constexpr int kIconSize = 64;

bool is_launcher(const gchar* name) {
  const char* launchers[] = {
      "env", "sh", "bash", "dash", "zsh", "fish", "ksh", "csh", "tcsh",
      "sudo", "pkexec", "flatpak", "snap", "bwrap", "xdg-open", "gjs",
      "electron", "mono", "dotnet", "javaw", "nodejs",
  };
  for (const char* launcher : launchers) {
    if (strcmp(name, launcher) == 0) return true;
  }
  const char* interpreters[] = {
      "python", "pypy", "node", "java", "perl", "ruby", "php", "lua", "wine",
  };
  for (const char* interpreter : interpreters) {
    if (!g_str_has_prefix(name, interpreter)) continue;
    const char* version = name + strlen(interpreter);
    while (g_ascii_isdigit(*version) || *version == '.') ++version;
    if (*version == '\0') return true;
  }
  return false;
}

gchar* segment_before_slash(const gchar* start, const gchar* suffix) {
  const gchar* end = strchr(start, '/');
  if (end == nullptr || end == start) return nullptr;
  g_autofree gchar* segment = g_strndup(start, end - start);
  return g_strconcat(segment, suffix, nullptr);
}

int match_score(GAppInfo* app, const gchar* path, const gchar* name,
                const gchar* snap_prefix, const gchar* flatpak_id) {
  const gchar* id = g_app_info_get_id(app);
  if (id != nullptr &&
      ((snap_prefix != nullptr && g_str_has_prefix(id, snap_prefix)) ||
       g_strcmp0(id, flatpak_id) == 0)) {
    return 3;
  }
  const gchar* program = g_app_info_get_executable(app);
  if (program == nullptr || *program == '\0') return 0;
  g_autofree gchar* program_path = g_find_program_in_path(program);
  g_autofree gchar* resolved =
      program_path == nullptr ? nullptr : realpath(program_path, nullptr);
  if (strcmp(program, path) == 0 ||
      (resolved != nullptr && strcmp(resolved, path) == 0)) {
    return 2;
  }
  g_autofree gchar* program_name = g_path_get_basename(program);
  return strcmp(program_name, name) == 0 ? 1 : 0;
}

GIcon* find_application_icon(const gchar* executable) {
  g_autofree gchar* resolved = realpath(executable, nullptr);
  const gchar* path = resolved == nullptr ? executable : resolved;
  g_autofree gchar* name = g_path_get_basename(path);
  if (is_launcher(name)) return nullptr;

  g_autofree gchar* snap_prefix =
      g_str_has_prefix(path, "/snap/")
          ? segment_before_slash(path + strlen("/snap/"), "_")
          : nullptr;
  const gchar* flatpak_app = strstr(path, "/flatpak/app/");
  g_autofree gchar* flatpak_id =
      flatpak_app == nullptr
          ? nullptr
          : segment_before_slash(flatpak_app + strlen("/flatpak/app/"),
                                 ".desktop");
  GList* apps = g_app_info_get_all();
  GIcon* best = nullptr;
  int best_score = 0;
  bool ambiguous = false;
  for (GList* entry = apps; entry != nullptr; entry = entry->next) {
    GAppInfo* app = G_APP_INFO(entry->data);
    GIcon* icon = g_app_info_get_icon(app);
    if (icon == nullptr) continue;
    const int score = match_score(app, path, name, snap_prefix, flatpak_id);
    if (score > best_score) {
      best = icon;
      best_score = score;
      ambiguous = false;
    } else if (score > 0 && score == best_score && !g_icon_equal(best, icon)) {
      ambiguous = true;
    }
  }
  GIcon* result =
      best == nullptr || ambiguous ? nullptr : G_ICON(g_object_ref(best));
  g_list_free_full(apps, g_object_unref);
  return result;
}

void respond_icon(FlMethodCall* call, GdkPixbuf* icon) {
  g_autofree gchar* png = nullptr;
  gsize size = 0;
  const bool has_png = icon != nullptr &&
      gdk_pixbuf_save_to_buffer(icon, &png, &size, "png", nullptr, nullptr);
  g_autoptr(FlValue) result =
      has_png ? fl_value_new_uint8_list(reinterpret_cast<guint8*>(png), size)
              : fl_value_new_null();
  g_autoptr(FlMethodResponse) response =
      FL_METHOD_RESPONSE(fl_method_success_response_new(result));
  fl_method_call_respond(call, response, nullptr);
}

void icon_loaded(GObject* source, GAsyncResult* result, gpointer data) {
  g_autoptr(FlMethodCall) call = FL_METHOD_CALL(data);
  g_autoptr(GdkPixbuf) pixbuf =
      gtk_icon_info_load_icon_finish(GTK_ICON_INFO(source), result, nullptr);
  respond_icon(call, pixbuf);
}

void icon_found(GObject*, GAsyncResult* result, gpointer data) {
  g_autoptr(FlMethodCall) call = FL_METHOD_CALL(data);
  g_autoptr(GIcon) icon =
      G_ICON(g_task_propagate_pointer(G_TASK(result), nullptr));
  GtkIconTheme* theme = gtk_icon_theme_get_default();
  g_autoptr(GtkIconInfo) info =
      theme == nullptr || icon == nullptr
          ? nullptr
          : gtk_icon_theme_lookup_by_gicon(
                theme, icon, kIconSize, GTK_ICON_LOOKUP_FORCE_SIZE);
  if (info == nullptr) {
    respond_icon(call, nullptr);
    return;
  }
  gtk_icon_info_load_icon_async(info, nullptr, icon_loaded,
                                g_steal_pointer(&call));
}

void find_icon_task(GTask* task, gpointer, gpointer data, GCancellable*) {
  gpointer icon = find_application_icon(static_cast<const gchar*>(data));
  g_task_return_pointer(task, icon, g_object_unref);
}

void handle_method_call(FlMethodChannel*, FlMethodCall* call, gpointer) {
  if (g_strcmp0(fl_method_call_get_name(call), "getApplicationIcon") != 0) {
    g_autoptr(FlMethodResponse) response =
        FL_METHOD_RESPONSE(fl_method_not_implemented_response_new());
    fl_method_call_respond(call, response, nullptr);
    return;
  }
  FlValue* args = fl_method_call_get_args(call);
  const gchar* executable =
      args != nullptr && fl_value_get_type(args) == FL_VALUE_TYPE_STRING
          ? fl_value_get_string(args)
          : nullptr;
  if (executable == nullptr || !g_path_is_absolute(executable)) {
    respond_icon(call, nullptr);
    return;
  }
  g_autoptr(GTask) task =
      g_task_new(nullptr, nullptr, icon_found, g_object_ref(call));
  g_task_set_task_data(task, g_strdup(executable), g_free);
  g_task_run_in_thread(task, find_icon_task);
}

}  // namespace

void register_application_icon_channel(FlBinaryMessenger* messenger) {
  g_autoptr(FlStandardMethodCodec) codec = fl_standard_method_codec_new();
  g_autoptr(FlMethodChannel) channel = fl_method_channel_new(
      messenger, APPLICATION_ID "/app", FL_METHOD_CODEC(codec));
  fl_method_channel_set_method_call_handler(channel, handle_method_call,
                                          nullptr, nullptr);
}
