-- The Flutter Database schema v23, used when restoring a backup from the desktop app.
PRAGMA user_version = 23;
CREATE TABLE "profiles" (
    "id" INTEGER NOT NULL,
    "type" TEXT NOT NULL,
    "label" TEXT NOT NULL,
    "current_group_name" TEXT NULL,
    "url" TEXT NOT NULL,
    "age_secret_key" TEXT NULL,
    "last_update_date" INTEGER NULL,
    "extend_type" TEXT NOT NULL,
    "script_id" INTEGER NULL,
    "match_target" TEXT NULL,
    "exit_targets" TEXT NOT NULL DEFAULT '{}',
    "auto_update_duration_millis" INTEGER NOT NULL,
    "subscription_info" TEXT NULL,
    "auto_update" INTEGER NOT NULL CHECK ("auto_update" IN (0, 1)),
    "selected_map" TEXT NOT NULL,
    "unfold_set" TEXT NOT NULL,
    "order" INTEGER NULL,
    "overrides" TEXT NULL,
    PRIMARY KEY ("id")
);
CREATE TABLE "scripts" (
    "id" INTEGER NOT NULL,
    "label" TEXT NOT NULL,
    "last_update_time" INTEGER NOT NULL,
    "url" TEXT NULL,
    "order" INTEGER NULL,
    PRIMARY KEY ("id")
);
CREATE TABLE "rules" (
    "id" INTEGER NOT NULL,
    "profile_id" INTEGER NULL REFERENCES profiles (id) ON DELETE CASCADE,
    "rule_action" TEXT NOT NULL,
    "content" TEXT NULL,
    "rule_target" TEXT NULL,
    "custom_exit" INTEGER NOT NULL DEFAULT 0 CHECK ("custom_exit" IN (0, 1)),
    "rule_provider" TEXT NULL,
    "sub_rule" TEXT NULL,
    "no_resolve" INTEGER NOT NULL DEFAULT 0 CHECK ("no_resolve" IN (0, 1)),
    "src" INTEGER NOT NULL DEFAULT 0 CHECK ("src" IN (0, 1)),
    "application_proxy_rule" INTEGER NOT NULL DEFAULT 0 CHECK ("application_proxy_rule" IN (0, 1)),
    "order" TEXT NULL,
    PRIMARY KEY ("id")
);
CREATE TABLE "disabled_rules" (
    "profile_id" INTEGER NOT NULL REFERENCES profiles (id) ON DELETE CASCADE,
    "rule_id" INTEGER NOT NULL REFERENCES rules (id) ON DELETE CASCADE,
    PRIMARY KEY ("profile_id", "rule_id")
);
CREATE TABLE "proxy_groups" (
    "id" INTEGER NOT NULL,
    "profile_id" INTEGER NOT NULL REFERENCES profiles (id) ON DELETE CASCADE,
    "name" TEXT NOT NULL,
    "type" TEXT NOT NULL,
    "proxies" TEXT NULL,
    "use" TEXT NULL,
    "definition" TEXT NOT NULL DEFAULT '{}',
    "order" TEXT NULL,
    PRIMARY KEY ("id")
);
CREATE TABLE "icon_records" (
    "url" TEXT NOT NULL,
    "last_accessed" INTEGER NOT NULL,
    PRIMARY KEY ("url")
);
CREATE TABLE "icon_sets" (
    "id" INTEGER NOT NULL,
    "name" TEXT NOT NULL,
    "url" TEXT NOT NULL,
    "icons" TEXT NOT NULL,
    "last_update_time" INTEGER NULL,
    "order" INTEGER NULL,
    PRIMARY KEY ("id")
);
CREATE TABLE "clash_providers" (
    "id" INTEGER NOT NULL,
    "kind" TEXT NOT NULL,
    "label" TEXT NOT NULL,
    "url" TEXT NOT NULL,
    "behavior" TEXT NULL,
    "format" TEXT NULL,
    "order" INTEGER NULL,
    PRIMARY KEY ("id")
);
CREATE TABLE "custom_proxies" (
    "id" INTEGER NOT NULL,
    "definition" TEXT NOT NULL,
    "order" TEXT NULL,
    "empty_options" TEXT NULL,
    PRIMARY KEY ("id")
);
CREATE TABLE "proxy_dialers" (
    "profile_id" INTEGER NOT NULL REFERENCES profiles (id) ON DELETE CASCADE,
    "proxy_id" INTEGER NOT NULL REFERENCES custom_proxies (id) ON DELETE CASCADE,
    "target" TEXT NOT NULL,
    PRIMARY KEY ("profile_id", "proxy_id")
);
CREATE TABLE "ip_qualities" (
    "ip" TEXT NOT NULL,
    "quality" TEXT NOT NULL,
    "checked_at" INTEGER NOT NULL,
    PRIMARY KEY ("ip")
);
