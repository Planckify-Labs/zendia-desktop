# Plugins

Plugins are small Luau scripts that add commands, keys, a side panel and reactions to browsing. Each one runs in its
own `zendia-plugin-host` process, in Luau's sandbox: no files, no processes, no network. A plugin reaches the
browser only through the `zendia` table, and each part of that table needs a capability the plugin declares. The
design is in `Architecture.md`, "Plugins". This page is for people who write plugins.

## A plugin's folder

A plugin is a folder in the profile's `plugins` folder (`<profile>/plugins/<id>/`):

```
plugins/page-notes/
  plugin.json
  main.luau
```

`plugin.json`:

```json
{
  "id": "page-notes",
  "name": "Page Notes",
  "version": "1.0.0",
  "author": "You",
  "description": "Notes per site, in a side panel.",
  "icon": "edit",
  "entry": "main.luau",
  "capabilities": ["commands", "keymaps", "panel", "storage", "events"],
  "settings": [{ "key": "per_origin", "label": "Group notes by site", "default": "true" }]
}
```

`id` names the plugin's folder, its data and its commands. `entry` is optional (`main.luau`) and must be inside the
folder. `icon` is one of Zendia's icon names (`IconGuide.md`).

Zendia lists the folder's plugins at start. Settings, Plugins shows each one with its capabilities and turns it on or
off. Which plugins are on is kept in `<profile>/plugins-state.json`. Removing a plugin there deletes its folder and its
data.

## The `zendia` table

| Call | Capability | What it does |
| --- | --- | --- |
| `zendia.command(name, title, fn)` | `commands` | A command in the palette (category Plugins), for keys and panel buttons. `fn(args)` gets the arguments of the key or button |
| `zendia.keymap(mode, keys, name)` | `keymaps` | A vim key for one of its commands: `zendia.keymap("n", "<leader>pn", "open")`. The user's own `keymaps` in `zendia.json` win |
| `zendia.invoke(command, args)` | `browser` | Runs a browser command (`tab.new`, `tab.close`, `navigate.back`, `settings.open`, ...) and raises its error. Commands that manage plugins, extensions, settings, profiles, passwords, the account, sync or privacy data, or that quit or restart the browser, are refused |
| `zendia.toast(text)` | `notify` | A toast, prefixed with the plugin's name |
| `zendia.panel(ui)` | `panel` | The plugin's side panel, as declared UI (below). Calling it again replaces the panel |
| `zendia.on(event, fn)` | `events` | `page_loaded` and `tab_activated`, each with `{ tab_id, url, title }` |
| `zendia.storage.get(key)`, `zendia.storage.set(key, value)` | `storage` | The plugin's own JSON store. `nil` deletes a key. Plugins can't read each other's |
| `zendia.log(text)` | none | A line in Zendia's log |
| `zendia.plugin_id` | none | The plugin's id |

A call without its capability raises an error, which `pcall` can catch. The UI process checks every request against
the manifest again, so a changed host can't reach past it.

## Declared UI

`zendia.panel` takes a tree of tables, drawn natively in Zendia's liquid glass with its motion and ink, like every
other panel. A plugin can't style it: it says what is there, and Zendia decides how it looks.

| Node | Fields |
| --- | --- |
| `column`, `row` | `spacing`, `children` |
| `panel` | `title`, `children` |
| `text` | `text`, `role` (`muted`, `accent`, `danger`, `warning`, `success`) |
| `icon` | `name`, `role` |
| `pill`, `chip` | `label`, `tone`, `action` |
| `button` | `label`, `icon`, `primary` (accent-filled), `tone`, `action` |
| `icon_button` | `icon`, `label` (its tooltip), `action` |
| `list_row` | `title`, `subtitle`, `icon`, `action` |
| `switch` | `label`, `on`, `action` |
| `toast` | `text` |

An `action` is the name of one of the plugin's commands, or `{ command = name, args = { ... } }`. Arguments reach the
command's function as strings.

## An example

```lua
zendia.command("note", "Add a Note for This Site", function(args)
  local notes = zendia.storage.get("notes") or {}
  table.insert(notes, args.text or "A note")
  zendia.storage.set("notes", notes)
  zendia.toast("Note added")
end)
zendia.keymap("n", "<leader>pn", "note")
zendia.panel({ type = "column", spacing = 8, children = {
  { type = "text", text = "Notes" },
  { type = "button", label = "Add a note", action = "note" },
}})
```

## Lifecycle

- A plugin starts when it is on and plugins are on (Settings, Plugins). Its script runs once, after the handshake.
- If its process ends, its commands and keys go and it shows Stopped. Restart in Settings starts it again.
- Turning it off stops its process.

The live suite is `.rport/qa-ublock/qa_plugins.py`.
