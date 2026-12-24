# Onboarding

The first run is one drop of glass over a valley. It asks for a name, a light and what to bring, becomes the sidebar and then
the window, shows what the browser can do by letting people do it, and ends as the address bar. The valley dissolves and the
real browser is behind it. There are no pages, steps or Next button: each thing on screen is the control.

## The moments

| Moment | On the stage | What happens | Takes effect |
| --- | --- | --- | --- |
| `hello` | The drop | It falls in and says hello. A press goes on | |
| `name` | The drop | A name for the space, typed into it | At once: the space is renamed |
| `light` | The drop | It's the sun. Sideways changes the colours, low is night | At once: the space's colours and scheme |
| `move` | Sidebar | The browsers found here float as drops. Pressed, one parts into what it can bring | At once: the import runs |
| `apps` | Sidebar | Sites drift by to be caught | At the end: pinned, and not loaded until opened |
| `ready` | Sidebar | Start browsing, or be shown around | |
| `ads` | Window | A page full of ads, wiped clean with the drop | |
| `agent` | Window | The agent's own side panel, with something to ask it for, or how to get an agent | Once asked: the agent is chosen and connected |
| `command` | Window | The command bar | |
| `keys` | Window | Whether to see Vim mode at all, then trying it on a page, then keeping it or not | Once answered |
| `end` | Window | The valley with everyone home, then the address bar and the browser | Engine and default browser at once |

## The browser it leads to

- The sidebar on the stage stands where the browser's does and is as wide (`Facts::sidebar`). On the right, everything stands
  the other way round, the valley too, so the village is never behind it: use `Play::across` and `Play::taken` for places.
  Its window buttons are the window's.
- The address bar at the end is where the browser opens its own (`compute_floating_bar_geometry`).
- At the end the browser gets the name and the light that were shown, also if neither was chosen. A space that has its own
  already keeps them.
- Behind the last moment is an empty tab. The Hub's `about:welcome` is never opened (`HubAdapter::open_initial_tabs`).

## Leaving and coming back

Back (also Escape), Skip, Skip setup and Start browsing are there throughout, and answers are kept while going back and
forth. Closing the browser half way goes on from the same moment next time. Settings and the command bar have Show Onboarding.
The stage only starts once the last session is back (`Onboarding::begin`), or it would take the name and the light for new
ones and overwrite them.

## The code

```
UI/Freya/src/ui/onboarding/
  stage/      draws and plays all of it. Knows nothing of the browser: told `Facts`, starts from `Answers`, asks with `Order`s
  view.rs     puts the stage in a window: one loop, the pointer, the keyboard, input methods, the accessibility nodes
  sounds.rs   what it sounds like: makes each `Cue` the stage hands over, on a thread that holds the sound card
  browser.rs  the browser's side: `Facts` and `Answers` from the model, each `Order` as commands
  assets/     the painted valley and village (baked by Meta/onboarding-art) and the marks
Libraries/BrowserCore/src/onboarding.rs, stub/onboarding.rs
              the moment, the sites that wait for the end, and `<profile>/onboarding.conf`
```

- `Play` (`stage/play.rs`) is the whole state. `advance(seconds)` moves it and says whether anything still moves, `paint`
  draws it. Everything that moves is a `Piece` (a spring for where glass is) or a `Fade`.
- The gallery's Onboarding section plays it with browsers and agents that aren't there, from any moment.
- Commands: `onboarding.open`, `restart`, `goto`, `set_sites`, `set_agent`, `finish` (the browser is behind the last moment)
  and `close`. The rest goes through the commands Settings uses.

## Sound

- The stage says what's to be heard (`stage/cue.rs`), and `sounds.rs` makes it. Nothing is recorded: all of it is soft tones
  on one five-note scale. The moments climb it, and so do the things that go into the sidebar.
- Only what somebody does is heard, and what comes of it. Nothing sounds before the first press, at rest, while rehearsing,
  or once the browser is there. Typing is silent.
- The button for it is with the ways out. It's on at first, and the gallery begins without. `ZENDIA_NO_AUDIO=1` begins
  without as well, for tests.
- The sound card is let go 20 seconds after the last sound, and when onboarding is over. Without one, it's silent.

## Keeping it smooth

- One task a window moves everything, once a frame, and only while something moves. At rest it asks for no frames. If
  something is due later (a blink, the next line), it sleeps until then.
- Freya draws the whole window for every frame. While the stage covers the browser, `browser.rs` moves the browser out of
  sight in a clipped box, where nothing is drawn. It stays mounted, and is drawn once under the stage while that rests, so
  it's no surprise to the graphics card when the valley goes.
- Meanwhile the browser is hidden from screen readers too. It has a role of its own (`Group`), or AccessKit wouldn't tell
  anyone what's in it once it's back.
- The valley is drawn once and kept while the sky is still. Everything else is glass over that picture.
- While it rests, what may be done next is played through on a stage of its own that nobody sees, a few pictures a
  frame (`stage/rehearsal.rs`): what the moment that's on leads to first, then what has the most to prepare. Shaders, icons and words are there already when something begins to move. A new moment, or
  something new to do in one, belongs in its list, and whatever the real stage is given (like the mascot) it needs too.
- If frames keep coming late, the valley is drawn with fewer px while it moves (`Play::quality`), and behind a window always.
- The window's glass isn't drawn behind its pages, which are solid.
- Reading another browser, asking the system, and connecting an agent happen on threads, which send `News` to the loop.
- Measure it in a release build, from Hello to the browser: `ZENDIA_PERF_LOG=<file>` writes what every frame spent. A test
  that starts half way and presses at once gives the stage no rest to prepare in, and shows pauses nobody else gets.
- A pause at the same place every time is a shader that wasn't rehearsed. On Mesa, `RADV_DEBUG=shaders` prints each one as
  it's compiled, and with an empty cache the times of the files in `mesa_shader_cache` say when.

## Rules for changing it

- Show a feature where the app has it, with the app's own glass, sizes and movement. Copy says only what the app does.
- A choice holds something real, not only words. Brand green is only for what's chosen.
- Nothing moves at rest but the mascot's blink. With Reduce Motion, everything is where it's going at once.
- Press effects are the app's own (`liquid_glass/press.rs`) and nothing more.
