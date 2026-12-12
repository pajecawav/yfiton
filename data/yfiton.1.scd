yfiton(1)

# NAME

yfiton - a notification daemon and control center for Wayland

# SYNOPSIS

*yfiton*

# DESCRIPTION

yfiton is a Rust clone of SwayNotificationCenter: it owns the
org.freedesktop.Notifications D-Bus name, renders popup notifications and a
control center panel on Wayland (layer-shell), and exposes a control API on
io.github.pajecawav.yfiton.cc.

A pop-up can be dismissed by swiping it to the right. Pulling it to the
left meets resistance and returns the pop-up to its original position.

# FILES

~/.config/yfiton/config.json
	Configuration (JSON). See yfiton-config(5).

~/.config/yfiton/theme.css
	GTK CSS theme overriding the built-in default.

# SEE ALSO

yfiton-client(1), yfiton-config(5)
