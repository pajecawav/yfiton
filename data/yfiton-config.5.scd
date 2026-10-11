yfiton-config(5)

# NAME

yfiton-config - the yfiton configuration file

# SYNOPSIS

~/.config/yfiton/config.json

# DESCRIPTION

JSON configuration. Unknown fields are rejected. All fields are optional;
defaults mirror SwayNotificationCenter.

# TOP-LEVEL FIELDS

*timeout* (int, seconds, default 10)
	Default notification timeout.

*timeout-low* (int, seconds, default 5)

*timeout-critical* (int, seconds, default 0)
	0 means critical notifications never expire.

*notification-window-width* (int, default 500)

*notification-icon-size* (int, default 64)

*image-visibility* ("always" | "when-available" | "never")

*control-center-width* (int, default 426)

*text-empty* (string, default "No Notifications")

*widgets* (array of strings)
	Ordered control center widgets: "title", "dnd", "notifications",
	"label", "buttons-grid", "menubar", "calendar", "backlight",
	"inhibitors".

*widget-config* (object)
	Per-widget options keyed by widget name, each carrying a "type"
	discriminator, e.g.:

	{
	  "widgets": ["title", "dnd", "notifications", "buttons-grid"],
	  "widget-config": {
	    "title": { "type": "title", "format": "Notifications" },
	    "buttons-grid": {
	      "type": "buttons-grid",
	      "buttons": [
	        { "label": "Lock", "command": "swaylock" }
	      ]
	    }
	  }
	}

*scripts* (array)
	Notification scripts run via sh -c with SWAYNC_* environment
	variables (SwayNotificationCenter compatible). Each script has an
	"exec" string, "run-on" ("receive" or "action") and optional
	matchers: "app-name", "summary", "body", "category",
	"desktop-entry", "urgency". The first matching script runs.

# EXAMPLE

A complete example is available in the repository README.
