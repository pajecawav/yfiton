yfiton-client(1)

# NAME

yfiton-client - control the yfiton notification daemon

# SYNOPSIS

*yfiton-client* <COMMAND>

# COMMANDS

*toggle-cc*
	Toggle the control center visibility.

*show-cc*, *hide-cc*
	Show or hide the control center.

*toggle-dnd*, *dnd-on*, *dnd-off*, *is-dnd*
	Manage the Do Not Disturb state.

*count*
	Print the number of live notifications.

*waybar*
	Stream Waybar JSON on stdout. The unread count includes history
	notifications received with the control center closed and resets
	when opened. Output also reflects Do Not Disturb and daemon availability.

*close-all*, *close-latest*
	Dismiss notifications.

*reload*
	Reload the daemon configuration and CSS.

*inhibitors*, *add-inhibitor* <name>, *remove-inhibitor* <name>
	Manage notification inhibitors.

*completions* <shell>
	Print shell completions (bash, zsh, fish, elvish, powershell).

# EXIT STATUS

0 on success, 1 on D-Bus errors (daemon not running), 2 on usage errors.
