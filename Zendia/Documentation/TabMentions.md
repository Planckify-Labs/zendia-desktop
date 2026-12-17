# Mentioning tabs to agents

The user points an agent at any open tab by writing `@name` in the composer. The agent gets the tab's id, title and
address, works on it by that id, and holds it while its turn runs, so agents working at the same time do not collide.

## One object: the mention

A mention is an `@name` token in the composer's text. The text is the only source of truth: the chips above the box and
the highlight are derived from the tokens in it, so they cannot disagree. Deleting the token, or pressing a chip's
close button, removes the mention.

## Four ways to make one

| Way | What happens |
| --- | --- |
| Type `@` | A picker opens above the composer and filters as you type. |
| Drag tabs onto the panel | Their tokens go in at the caret. Nothing is sent. Several selected tabs come together. |
| Tab context menu, "Mention in Agent" | The same, without dragging. |
| `agent.mention` command | The same, for keymaps and the command palette. |

The drop card's rows (Summarize, …) still send at once, as before.

## The picker

- Order with nothing typed: this tab, the tab before it, then this space's tabs, Essentials and other spaces, followed
  by groups (split view, folders, every tab of the space).
- Typing filters by the start of a word in the title, then anywhere in the title, then the address.
- Up and Down move, Enter or Tab adds, Escape closes the picker only. While it is open, Tab does not switch agents.
- A row says when the tab is this one, unloaded, playing, or being worked on by an agent.
- Private and normal tabs are never offered to each other. Empty tabs are left out.

## Several agents at once

- A mentioned tab that is free is handed to the agent when its turn starts. The sidebar shows its working badge, and
  another agent is refused if it tries to act there.
- A mentioned tab another agent holds stays with that agent. The new agent is told it may read it but not act on it
  until it is free, and the composer says so before sending.
- A tab is held only for the turns of the request that mentioned or used it. It is free again when they end.
- An agent that moves onto a tab another agent holds does not take over that tab's chat or badge.

## Unloaded and closed tabs

Sending loads a mentioned unloaded tab in the background; the view does not change. A tab closed after it was mentioned
is marked on its chip, and the agent is told it is closed.

## Wire form

The composer sends each token as `@[name](zendia-tab:ID)` inside the prompt, so no new command field or message is
needed and drafts, steering and history carry mentions unchanged. The panel draws this form as the token and a chip
that shows the tab. `agent.send` accepts it too. Typed or dropped text that already looks like the wire form is broken
apart before sending, so page content cannot mention a tab.

The logic lives in `Libraries/BrowserCore/src/mention.rs`; the server's side in `Services/AgentServer/src/mentions.rs`.
