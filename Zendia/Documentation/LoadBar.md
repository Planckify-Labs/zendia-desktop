# Load bar

The pill in the gap over the page card's top edge that says how the page's load is going. The old Zendia had Zen's
grey pill there (`#zen-loading-progress-bar`: 5rem by 0.4rem, pulsing, a sliding fill after 3 s). Zendia's says more,
in Zendia's colours, and still reads at a glance.

## What it says

| State | Shows | Colour |
| --- | --- | --- |
| Waiting: the request is out, the site hasn't answered | a short pill (28 px), breathing | primary (Normal green) |
| Building: a new document took over | the pill widens into a 76 px track and fills from the left | primary |
| Slow: no answer after 3 s, or still building after 8 s | the whole track, a sheen sweeping through the fill | secondary (`warning`, Explorer orange) |
| Finished | the fill runs to the end, brightens, and the pill shrinks into its middle | primary |
| Stopped (stop pressed, navigation cancelled) | greys and fades | `text-muted` |
| Crashed (the page's process died while loading) | red, then fades | `danger` |

When an agent drives the tab, the primary is the agent's colour instead, so you can tell who is loading it.
With reduced motion there is no breathing and no sweep.

The engine reports no byte progress, so the fill is an honest estimate: waiting stays near the start, building eases
toward 90 %, and only a finish reaches the end.

## Where it sits

- The gap above the page card, centred on the page (between any Split side panels). It takes no clicks and never covers
  the page.
- Where there is no gap (multiple toolbars: the card sits right under the toolbar), a 3 px pill rides the address field's
  bottom edge, above the toolbar.
- In a split, every pane shows its own load in the gap above it: the window's gap for the top row, the gap between panes
  lower down. Panes that aren't active show it dimmer.

The closed Slide panels' sticks follow the same rule (the user, 2026-12-06): they sit in the gutter beside the card, not
on the page. On the sidebar's side that gutter is the sidebar's resize strip, so there only the 104 px around the stick
opens the panel and the rest of the strip still resizes the sidebar.

## How it works

- Core: `Libraries/BrowserCore/src/page_load.rs` (`PageLoad`, `LoadSignal`), kept per tab in `BrowserModel::page_loads`
  and published as `Event::PageLoadChanged`. Fed by `StubBackend::feed_tab_updated` (loading on/off, and a changed title
  or favicon, which a new document resets: the site answered), `feed_tab_load_started` (`view_load_start`; a link
  followed while the page builds starts a new load), `feed_tab_load_finished` (`view_load_finish`) and
  `feed_tab_load_crashed` (`view_web_content_crashed`).
- The engine sends "not loading" just before "finished", so a stop only counts once no finish follows it (150 ms in the
  bar).
- View: `UI/Freya/src/ui/page/load_bar.rs` (`PageLoadBar`), mounted by `chrome/window.rs` for a lone page and by
  `page/page_area.rs` per split pane; `LoadBarGap` carries the window's gap down to the panes. It asks for frames only
  while a load runs and through its ending.
