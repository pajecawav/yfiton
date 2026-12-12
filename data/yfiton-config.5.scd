yfiton-config(5)

# NAME

yfiton-config - the yfiton configuration file

# SYNOPSIS

~/.config/yfiton/config.json

# DESCRIPTION

JSON configuration. Unknown fields are rejected. Top-level fields are optional.

# TOP-LEVEL FIELDS

*timeout* (int, seconds, default 10)
	Default notification timeout.

*timeout_low* (int, seconds, default 5)

*timeout_critical* (int, seconds, default 0)
	0 means critical notifications never expire.

*notification_window_width* (int, default 396)

*notification_icon_size* (int, default 20)

*image_visibility* ("always" | "when-available" | "never")

*control_center_width* (int, default 408)

*hide_on_action* (boolean, default true)
	Hide the control center when invoking a notification action from
	history. Set to false to handle several notifications without reopening
	the center. This setting does not affect whether the notification
	itself is dismissed.

*text_empty* (string, default "No notifications")

*widgets* (array of strings)
	Ordered control center widgets: "title", "dnd", "notifications",
	"label", "buttons-grid", "menubar", "calendar", "backlight",
	"inhibitors", "volume", "mpris".

	The "volume" widget controls the default output and shows an expandable
	mixer for apps with active playback streams.

*widget_config* (object)
	Per-widget options keyed by widget name, each carrying a "type"
	discriminator, e.g.:

```
{
  "widgets": ["title", "dnd", "notifications", "buttons-grid"],
  "widget_config": {
    "title": { "type": "title", "format": "Notifications" },
    "buttons-grid": {
      "type": "buttons-grid",
      "buttons": [
        { "label": "Lock", "command": "swaylock" }
      ]
    }
  }
}
```

*notification_rules* (array)
	Ordered rules for delivery by application. Each rule has an *app* key
	(exact desktop entry or application name) and a *delivery* value:
	"history-only", "popup-only", or "ignore". The first match wins.
	Popup-only notifications still respect Do Not Disturb.

*scripts* (array)
	Notification scripts run via sh -c with SWAYNC_* environment
	variables (SwayNotificationCenter compatible). Each script has an
	"exec" string, "run_on" ("receive" or "action") and optional
	matchers: "app_name", "summary", "body", "category",
	"desktop_entry", "urgency". The first matching script runs.
