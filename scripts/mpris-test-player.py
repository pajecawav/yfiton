#!/usr/bin/env python3
"""Minimal MPRIS player for the isolated Sway test session."""
import sys

from gi.repository import Gio, GLib

name, status, seekable = sys.argv[1:]
seekable = seekable == "true"
path = "/org/mpris/MediaPlayer2"
player_interface = "org.mpris.MediaPlayer2.Player"
track = "/test/track"
position = 10_000_000
duration = 120_000_000
bus = Gio.bus_get_sync(Gio.BusType.SESSION)
xml = Gio.DBusNodeInfo.new_for_xml(f"""<node>
  <interface name="org.mpris.MediaPlayer2">
    <property name="Identity" type="s" access="read"/>
  </interface>
  <interface name="{player_interface}">
    <method name="Play"/>
    <method name="Pause"/>
    <method name="Next"/>
    <method name="Previous"/>
    <method name="SetPosition">
      <arg type="o" direction="in"/>
      <arg type="x" direction="in"/>
    </method>
    <property name="PlaybackStatus" type="s" access="read"/>
    <property name="Metadata" type="a{{sv}}" access="read"/>
    <property name="CanPlay" type="b" access="read"/>
    <property name="CanPause" type="b" access="read"/>
    <property name="CanGoNext" type="b" access="read"/>
    <property name="CanGoPrevious" type="b" access="read"/>
    <property name="CanSeek" type="b" access="read"/>
    <property name="Position" type="x" access="read"/>
    <property name="Rate" type="d" access="read"/>
    <signal name="Seeked"><arg type="x"/></signal>
  </interface>
</node>""")


def property_value(_bus, _name, _path, _interface, prop):
    values = {
        "Identity": GLib.Variant("s", name),
        "PlaybackStatus": GLib.Variant("s", status),
        "Metadata": GLib.Variant("a{sv}", {
            "xesam:title": GLib.Variant("s", f"Track by {name}"),
            "xesam:artist": GLib.Variant("as", ["Test artist"]),
            "mpris:length": GLib.Variant("x", duration),
            "mpris:trackid": GLib.Variant("o", track),
        }),
        "CanPlay": GLib.Variant("b", True),
        "CanPause": GLib.Variant("b", True),
        "CanGoNext": GLib.Variant("b", True),
        "CanGoPrevious": GLib.Variant("b", True),
        "CanSeek": GLib.Variant("b", seekable),
        "Position": GLib.Variant("x", position),
        "Rate": GLib.Variant("d", 1.0),
    }
    return values[prop]


def call(_bus, _name, _path, _interface, method, parameters, invocation):
    global position, status
    print(method, parameters.unpack(), flush=True)
    if method in ("Play", "Pause"):
        status = "Playing" if method == "Play" else "Paused"
        bus.emit_signal(
            None, path, "org.freedesktop.DBus.Properties", "PropertiesChanged",
            GLib.Variant("(sa{sv}as)", (player_interface, {
                "PlaybackStatus": GLib.Variant("s", status),
            }, [])),
        )
    elif method == "SetPosition":
        track_id, target = parameters.unpack()
        assert seekable and track_id == track and 0 <= target <= duration
        position = target
        bus.emit_signal(None, path, player_interface, "Seeked", GLib.Variant("(x)", (position,)))
    invocation.return_value(None)


for interface in xml.interfaces:
    bus.register_object(path, interface, call, property_value, None)
bus.call_sync(
    "org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus",
    "RequestName", GLib.Variant("(su)", (f"org.mpris.MediaPlayer2.{name}", 0)),
    None, Gio.DBusCallFlags.NONE, -1, None,
)
GLib.MainLoop().run()
