# Copyright (c) 2026-present, the Zendia developers.
#
# SPDX-License-Identifier: BSD-2-Clause

"""The desktop's settings portal, as far as Zendia reads it: the hidden desktop answers as GNOME's and GTK's do.
`Desktop.set_color_scheme()` changes the color scheme through the interface `zendia.Test`, and the portal then says so,
as a desktop's does."""

import gi

gi.require_version("Gio", "2.0")
from gi.repository import Gio, GLib  # noqa: E402

INTERFACES = Gio.DBusNodeInfo.new_for_xml(
    """<node><interface name="org.freedesktop.portal.Settings">
    <method name="ReadOne"><arg type="s" direction="in"/><arg type="s" direction="in"/><arg type="v" direction="out"/>
    </method><signal name="SettingChanged"><arg type="s"/><arg type="s"/><arg type="v"/></signal></interface>
    <interface name="zendia.Test"><method name="SetColorScheme"><arg type="u" direction="in"/></method></interface></node>"""
).interfaces
SETTINGS = {("org.freedesktop.appearance", "contrast"): 0, ("org.freedesktop.appearance", "color-scheme"): 0}


def answer(connection, _sender, path, interface, _method, arguments, invocation) -> None:
    if interface == "zendia.Test":
        key = ("org.freedesktop.appearance", "color-scheme")
        SETTINGS[key] = arguments.unpack()[0]
        changed = GLib.Variant("(ssv)", (*key, GLib.Variant("u", SETTINGS[key])))
        connection.emit_signal(None, path, INTERFACES[0].name, "SettingChanged", changed)
        invocation.return_value(None)
        return
    value = SETTINGS.get(arguments.unpack())
    if value is None:
        invocation.return_dbus_error("org.freedesktop.portal.Error.NotFound", "Requested setting not found")
    else:
        invocation.return_value(GLib.Variant("(v)", (GLib.Variant("u", value),)))


bus = Gio.bus_get_sync(Gio.BusType.SESSION)
for offered in INTERFACES:
    bus.register_object("/org/freedesktop/portal/desktop", offered, answer, None, None)
Gio.bus_own_name_on_connection(
    bus, "org.freedesktop.portal.Desktop", Gio.BusNameOwnerFlags.NONE, lambda *_: print("ready", flush=True), None
)
GLib.MainLoop().run()
