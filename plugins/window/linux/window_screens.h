#ifndef WINDOW_SCREENS_H_
#define WINDOW_SCREENS_H_

#include <gio/gio.h>

#include "include/window/window_plugin.h"

struct ScreenSaverState {
  GDBusProxy* proxy;
  guint revision;
  bool active;
};

struct WindowScreensState {
  GDBusProxy* user;
  GDBusProxy* session;
  gchar* session_path;
  guint session_revision;
  bool session_unseen;
  ScreenSaverState savers[2];
  bool unseen;
  bool started;
};

void window_screens_start(WindowPlugin* self);
void window_screens_dispose(WindowPlugin* self);

#endif  // WINDOW_SCREENS_H_
