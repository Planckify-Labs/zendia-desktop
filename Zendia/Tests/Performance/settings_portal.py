# Copyright (c) 2026-present, the Zendia developers.
#
# SPDX-License-Identifier: BSD-2-Clause

"""The desktop's settings portal, as far as Zendia reads it: the hidden desktop answers as GNOME's and GTK's do."""

import gi

gi.require_version("Gio", "2.0")
from gi.repository import Gio, GLib  # noqa: E402

INTERFACE = Gio.DBusNodeInfo.new_for_xml(
    """<node><interface name="org.freedesktop.portal.Settings">
    <method name="ReadOne"><arg type="s" direction="in"/><arg type="s" direction="in"/><arg type="v" direction="out"/>
    </method></interface></node>"""
).interfaces[0]
SETTINGS = {("org.freedesktop.appearance", "contrast"): 0, ("org.freedesktop.appearance", "color-scheme"): 0}


def answer(_connection, _sender, _path, _interface, _method, arguments, invocation) -> None:
    value = SETTINGS.get(arguments.unpack())
    if value is None:
        invocation.return_dbus_error("org.freedesktop.portal.Error.NotFound", "Requested setting not found")
    else:
        invocation.return_value(GLib.Variant("(v)", (GLib.Variant("u", value),)))


bus = Gio.bus_get_sync(Gio.BusType.SESSION)
bus.register_object("/org/freedesktop/portal/desktop", INTERFACE, answer, None, None)
Gio.bus_own_name_on_connection(
    bus, "org.freedesktop.portal.Desktop", Gio.BusNameOwnerFlags.NONE, lambda *_: print("ready", flush=True), None
)
GLib.MainLoop().run()
