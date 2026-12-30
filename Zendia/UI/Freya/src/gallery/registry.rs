/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Extensible registry of gallery sections and named states, CLI option parsing, and a logging [`BrowserCore`]
//! decorator around [`StubBackend`] so every command invoked from the gallery is visible in the UI as well as stderr.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use zendia_browser_core::BrowserCore;
use zendia_browser_core::commands::{Command, CommandDescriptor, CommandError, CommandResult};
use zendia_browser_core::events::Subscription;
use zendia_browser_core::model::{BrowserModel, ThemeScheme, WindowId};
use zendia_browser_core::stub::StubBackend;

/// One named state selectable within a gallery section.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GalleryStateSpec {
    pub id: &'static str,
    pub label: &'static str,
    pub description: &'static str,
}

/// Metadata for a top-level section in the gallery's left navigation list.
///
/// Later phases add their surfaces by appending a [`GallerySectionSpec`] to [`GALLERY_SECTIONS`] and handling its `id`
/// in [`crate::gallery::sections`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GallerySectionSpec {
    pub id: &'static str,
    pub title: &'static str,
    pub phase: u8,
    pub icon: &'static str,
    pub summary: &'static str,
    pub states: &'static [GalleryStateSpec],
}

/// Ordered registry of all sections shown in `zendia-gallery`.
pub const GALLERY_SECTIONS: &[GallerySectionSpec] = &[
    GallerySectionSpec {
        id: "theme",
        title: "Theme & Palette",
        phase: 0,
        icon: "palette",
        summary: "Tokyonight Moon/Day palette, semantic roles, agent brand colors, glass, radii, and typography.",
        states: &[
            GalleryStateSpec {
                id: "all",
                label: "Overview",
                description: "Palette swatches, key semantic roles, and glass preview.",
            },
            GalleryStateSpec {
                id: "palette",
                label: "Palette & Agents",
                description: "All 17 Tokyonight tokens and per-agent brand colors.",
            },
            GalleryStateSpec {
                id: "roles",
                label: "Semantic Roles",
                description: "UI, mode, Markdown, and effort-level color roles.",
            },
            GalleryStateSpec {
                id: "glass",
                label: "Glass & Scales",
                description: "Glass translucency vs solid fallback, corner radii, and font sizes.",
            },
        ],
    },
    GallerySectionSpec {
        id: "liquid-glass",
        title: "Liquid Glass",
        phase: 0,
        icon: "float",
        summary: "glisse's Liquid Glass ported to Freya, made practical: adaptive glass, appearance settings, scroll edges, merging shapes.",
        states: &[
            GalleryStateSpec {
                id: "overview",
                label: "Glass page",
                description: "glisse's Glass page: the tab bar over Ventura, the lens sliders, and a lens to drag.",
            },
            GalleryStateSpec {
                id: "tab-bar",
                label: "Tab bar",
                description: "A row of tabs on glass: the selection springs between them, follows a drag, and lifts into a lens while held.",
            },
            GalleryStateSpec {
                id: "lens",
                label: "Lens",
                description: "A circle of glass bent all the way to its middle: drag it, and set what it's made of.",
            },
            GalleryStateSpec {
                id: "glass",
                label: "Glass",
                description: "Regular frosts what's behind it, Clear lets it through, Default is the glass controls are made of. Press one, and drag.",
            },
            GalleryStateSpec {
                id: "slider",
                label: "Slider",
                description: "A slider whose thumb, held, lifts into a lens over its track.",
            },
            GalleryStateSpec {
                id: "browser",
                label: "In a browser",
                description: "Glass where something moves behind it: a toolbar and find bar over a scrolling page, with the scroll edge effect, small glass flipping light and dark, and Clear media controls dimming a bright video.",
            },
            GalleryStateSpec {
                id: "motion",
                label: "Motion",
                description: "Glass that materializes instead of fading, shapes that merge as they come together, and a press light that spreads to its neighbours.",
            },
            GalleryStateSpec {
                id: "physics",
                label: "Physics",
                description: "How glass moves: a spring tuned by duration and bounce, a flickable tab bar and slider that rubber-band and stretch with speed, a menu morphing out of its button, badges splitting and absorbed, and a sheet dragged between heights.",
            },
            GalleryStateSpec {
                id: "ink",
                label: "Ink",
                description: "Text and icons on the window's glass over a white window, a black terminal and a wallpaper, for every swatch of the space theme picker: today's ink above, the ink system's below, with the contrast each role reaches.",
            },
            GalleryStateSpec {
                id: "icons",
                label: "Icon test",
                description: "One filled, rounded icon at every size: solid, duotone, on a glass button, made of glass, and with a glass back, over pages and wallpapers, with the glass's settings to tune.",
            },
            GalleryStateSpec {
                id: "shapes",
                label: "Shapes",
                description: "Concentric corners nested from the window's, what pinched and flared corners look like, and the desktop's control sizes.",
            },
        ],
    },
    GallerySectionSpec {
        id: "kit",
        title: "Component Kit",
        phase: 0,
        icon: "sliders",
        summary: "Every shared component in all visual states, ready for built-in surfaces and declared UI.",
        states: &[
            GalleryStateSpec {
                id: "all",
                label: "All Components",
                description: "Complete showcase of panels, controls, lists, confirmations, popovers, and motion.",
            },
            GalleryStateSpec {
                id: "surfaces",
                label: "Panels, Pills & Toasts",
                description: "GlassPanel, Pill tones/dots/icons, and Toast banners.",
            },
            GalleryStateSpec {
                id: "controls",
                label: "Controls",
                description: "IconButton (normal, hover, active, disabled), KitChip, KitSwitch, and KitSlider.",
            },
            GalleryStateSpec {
                id: "lists",
                label: "Lists, Keys & Prompts",
                description: "KeyLabel styles, ListRow cursor/selection states, and normal/danger ConfirmationCard.",
            },
            GalleryStateSpec {
                id: "overlays",
                label: "Popover & Transitions",
                description: "AnchoredPopover through Portal and Fade/Slide transitions with Replay.",
            },
        ],
    },
    GallerySectionSpec {
        id: "icons",
        title: "Icon Table",
        phase: 0,
        icon: "palette",
        summary: "Every meaning in ICON_TABLE at every size, beside text, on light, dark and glass, with the metaphor and duotone tests and every animation.",
        states: &[
            GalleryStateSpec {
                id: "all",
                label: "Interface Icons",
                description: "Every interface meaning at 12, 16, 20 and 32px, with a settings panel: size, backdrop, colour, duotone, Increase Contrast, labels hidden, beside text.",
            },
            GalleryStateSpec {
                id: "motion",
                label: "Animated Icons",
                description: "State changes, confirmation, progress, activity, events and the library's hover, playing on their own, with and without Reduce Motion.",
            },
            GalleryStateSpec {
                id: "spaces",
                label: "Space Icons",
                description: "The separate set people pick for their spaces.",
            },
            GalleryStateSpec {
                id: "aliases",
                label: "Synonyms",
                description: "Other names for each meaning, and the space icon each former space name shows now.",
            },
        ],
    },
    GallerySectionSpec {
        id: "declared",
        title: "Declared UI",
        phase: 0,
        icon: "code",
        summary: "Sample zendia-module-api UiNode trees rendered natively through DeclaredUi and the kit.",
        states: &[
            GalleryStateSpec {
                id: "panel",
                label: "Panel",
                description: "Sample panel tree with handled core commands and unhandled custom commands.",
            },
            GalleryStateSpec {
                id: "agent",
                label: "Agent Output",
                description: "Sample agent declared card with key labels, status pills, and confirmation.",
            },
        ],
    },
    GallerySectionSpec {
        id: "page",
        title: "Page Surfaces",
        phase: 0,
        icon: "split",
        summary: "PageStage placeholder rectangles (single, split, overlay) plus stub-driven InputServer overlay.",
        states: &[
            GalleryStateSpec {
                id: "single",
                label: "Single Page",
                description: "One gray page placeholder filling PageStage.",
            },
            GalleryStateSpec {
                id: "split",
                label: "Two Side by Side",
                description: "Two placeholder page surfaces side by side with active pane focus ring.",
            },
            GalleryStateSpec {
                id: "overlay",
                label: "Page + Overlay",
                description: "Placeholder page with a floating Glance-style card and InputServer overlay.",
            },
            GalleryStateSpec {
                id: "input",
                label: "InputServer Overlay",
                description: "Interactive stub InputServer events: mode pill, pending keys, and which-key popup.",
            },
        ],
    },
    GallerySectionSpec {
        id: "keymap",
        title: "Standard Keymap",
        phase: 0,
        icon: "keyboard",
        summary: "Compiled standard.toml profile from Libraries/Keymap rendered with KeyLabel and live dispatch.",
        states: &[
            GalleryStateSpec {
                id: "all",
                label: "All Bindings",
                description: "Every binding in the standard browser key table.",
            },
            GalleryStateSpec {
                id: "navigation",
                label: "Tabs & Navigation",
                description: "Tab management and page navigation shortcuts.",
            },
            GalleryStateSpec {
                id: "debug",
                label: "Debug & Input",
                description: "Debug shortcuts that drive stub InputServer events.",
            },
        ],
    },
    GallerySectionSpec {
        id: "window-shell",
        title: "Window shell",
        phase: 1,
        icon: "window",
        summary: "Window layout, single/multiple/collapsed toolbar layouts, and left/right vertical sidebar frame.",
        states: &[
            GalleryStateSpec {
                id: "single-left",
                label: "Single · Left",
                description: "Single toolbar inside expanded left sidebar over rounded inset page card.",
            },
            GalleryStateSpec {
                id: "single-right",
                label: "Single · Right",
                description: "Single toolbar inside expanded right sidebar with mirrored bottom actions.",
            },
            GalleryStateSpec {
                id: "multiple-left",
                label: "Multiple · Left",
                description: "Full-width top toolbar paired with expanded left vertical sidebar.",
            },
            GalleryStateSpec {
                id: "multiple-right",
                label: "Multiple · Right",
                description: "Full-width top toolbar paired with expanded right vertical sidebar.",
            },
            GalleryStateSpec {
                id: "collapsed-left",
                label: "Collapsed · Left",
                description: "Full-width top toolbar paired with collapsed icon-only left sidebar.",
            },
            GalleryStateSpec {
                id: "collapsed-right",
                label: "Collapsed · Right",
                description: "Full-width top toolbar paired with collapsed icon-only right sidebar.",
            },
        ],
    },
    GallerySectionSpec {
        id: "menus",
        title: "Menus & About",
        phase: 1,
        icon: "menu",
        summary: "Zen-styled app menu, Ladybird-styled page/link/image/media/tab context menus, <select> dropdown, and About dialog.",
        states: &[
            GalleryStateSpec {
                id: "app-menu-vim-off",
                label: "App Menu (Vim Off)",
                description: "Application menu with built-in entries, zoom row, and Vim mode switch off.",
            },
            GalleryStateSpec {
                id: "app-menu-vim-on",
                label: "App Menu (Vim On)",
                description: "Application menu reflecting Vim mode enabled in BrowserCore.",
            },
            GalleryStateSpec {
                id: "app-menu-submenu",
                label: "App Menu Submenu",
                description: "Application menu with the Help and Report submenu expanded.",
            },
            GalleryStateSpec {
                id: "context-page",
                label: "Page Context",
                description: "Ladybird page context menu with Zendia Ask, Split View, and Glance contributions.",
            },
            GalleryStateSpec {
                id: "context-editable",
                label: "Editable & Spelling",
                description: "Editable field context menu with spelling guesses and text edit actions.",
            },
            GalleryStateSpec {
                id: "context-selection",
                label: "Selected Text",
                description: "Selected text context menu with Look Up, Copy, Search, and highlight link.",
            },
            GalleryStateSpec {
                id: "context-link",
                label: "Link Context",
                description: "Link context menu with Open in New Tab/Window/Private, Copy Link, and Download.",
            },
            GalleryStateSpec {
                id: "context-image",
                label: "Image Context",
                description: "Linked image context menu with link actions and image open/copy/save actions.",
            },
            GalleryStateSpec {
                id: "context-media",
                label: "Media Context",
                description: "Playing video and paused muted audio context menus with checkable Loop.",
            },
            GalleryStateSpec {
                id: "context-tab",
                label: "Tab Context",
                description: "Zendia tab context menu rendered in Ladybird's native menu look.",
            },
            GalleryStateSpec {
                id: "select-dropdown",
                label: "Select Dropdown",
                description: "HTML <select> popup with option groups, checkmark, disabled item, and separators.",
            },
            GalleryStateSpec {
                id: "about-dialog",
                label: "About Dialog",
                description: "About Zendia dialog with the logo, version copy pill, Ladybird attribution, and links.",
            },
        ],
    },
    GallerySectionSpec {
        id: "sidebar",
        title: "Sidebar",
        phase: 2,
        icon: "sidebar",
        summary: "Vertical tabs, essentials grid and promo, pinned tabs with Clear, collapsible folders, inline tab renamer, spaces with gradient cross-fade, drag reorder, and sidebar notification.",
        states: &[
            GalleryStateSpec {
                id: "full-populated",
                label: "Full Populated",
                description: "Essentials grid (3 tiles), 2 pinned tabs, expanded UI Spec folder, collapsed Engine folder, normal tabs, and 2 spaces.",
            },
            GalleryStateSpec {
                id: "collapsed-folder-active",
                label: "Collapsed Active Child",
                description: "Collapsed Engine folder keeping its active child tab visible below the header.",
            },
            GalleryStateSpec {
                id: "tab-renamer",
                label: "Tab Renamer",
                description: "Inline rename field active on a tab row (Enter commits via tab.rename, Escape cancels).",
            },
            GalleryStateSpec {
                id: "space-work",
                label: "Space: Work",
                description: "Switched to the Work space with teal-blue backdrop gradient, briefcase header, and shared essentials.",
            },
            GalleryStateSpec {
                id: "notification-visible",
                label: "Notification",
                description: "Update Complete! sidebar notification card at the foot of the sidebar with dismiss and link rows.",
            },
            GalleryStateSpec {
                id: "empty-essentials-promo",
                label: "Essentials Promo",
                description: "Empty essentials state displaying Zen's Add to Essentials promo card above the space.",
            },
            GalleryStateSpec {
                id: "tab-states",
                label: "Tab States",
                description: "Audible, muted, loading spinner, hovered close button, placeholder favicon, and Clear separator button.",
            },
            GalleryStateSpec {
                id: "drag-reorder",
                label: "Drag Reorder",
                description: "Active drag reorder preview with translucent tab ghost and accent drop insertion bar.",
            },
            GalleryStateSpec {
                id: "nested-folders",
                label: "Nested Folders",
                description: "Four folder levels (UI Spec / Design / Research / Notes): one frosted card, subfolders indented inside it.",
            },
            GalleryStateSpec {
                id: "collapsed-sidebar",
                label: "Collapsed Sidebar",
                description: "Collapsed icon-only sidebar showing essentials, pinned tabs, folders, normal tabs, and space switcher.",
            },
            GalleryStateSpec {
                id: "collapsed-rename",
                label: "Collapsed Rename",
                description: "Renaming a folder in the icon-only sidebar: the floating name box beside the rail.",
            },
        ],
    },
    GallerySectionSpec {
        id: "address-bar",
        title: "Address bar",
        phase: 3,
        icon: "search",
        summary: "Floating address bar, ranked results (search, URL, tabs, bookmarks, history, actions), Actions command palette, and Site Data Panel.",
        states: &[
            GalleryStateSpec {
                id: "floating-empty",
                label: "Floating Empty",
                description: "Centered floating address bar opened empty for a new tab showing top site suggestions.",
            },
            GalleryStateSpec {
                id: "floating-results",
                label: "Results: Architecture",
                description: "Floating address bar querying \"Architecture\" with highlighted search row and Switch to Tab row.",
            },
            GalleryStateSpec {
                id: "results-mixed",
                label: "Results: URL & Mixed",
                description: "Direct URL visit row paired with matching open tabs, bookmarks, and history entries.",
            },
            GalleryStateSpec {
                id: "actions-unfiltered",
                label: "Actions Unfiltered",
                description: "Command palette (Actions mode) with Zen global actions and active keymap labels.",
            },
            GalleryStateSpec {
                id: "actions-filtered",
                label: "Actions Filtered",
                description: "Command palette filtered by \"tab\" showing fuzzy-ranked command matches.",
            },
            GalleryStateSpec {
                id: "actions-empty",
                label: "Actions No Match",
                description: "Command palette empty state when no command matches the typed filter.",
            },
            GalleryStateSpec {
                id: "site-not-secure",
                label: "Site Panel (HTTP)",
                description: "Site Data Panel on a not-secure http:// page with action row, extensions, tracking protection, and warning badge.",
            },
            GalleryStateSpec {
                id: "site-secure-perms",
                label: "Site Panel (HTTPS)",
                description: "Site Data Panel on a secure https:// page with granted/blocked permissions, cookies, and bookmarked state.",
            },
            GalleryStateSpec {
                id: "site-internal",
                label: "Site Panel (Internal)",
                description: "Site Data Panel on an internal about:newtab page.",
            },
        ],
    },
    GallerySectionSpec {
        id: "split-glance",
        title: "Split view & Glance",
        phase: 4,
        icon: "split",
        summary: "Split view side by side, stacked and as a grid, resize handles, drop zones for a dragged tab, the sidebar's split group row, and Glance.",
        states: &[
            GalleryStateSpec {
                id: "two-pane",
                label: "Two Panes",
                description: "Two tabs side by side with the accent ring on the active pane and the group row in the sidebar.",
            },
            GalleryStateSpec {
                id: "stacked",
                label: "Stacked",
                description: "Two tabs stacked top and bottom.",
            },
            GalleryStateSpec {
                id: "grid",
                label: "Grid",
                description: "Three panes: two stacked on the left, one at full height on the right.",
            },
            GalleryStateSpec {
                id: "resize",
                label: "Resizing",
                description: "A resize handle held mid-drag with the panes at 62% and 38%.",
            },
            GalleryStateSpec {
                id: "drop-zones",
                label: "Drop Zones",
                description: "A sidebar tab dragged over the page, highlighting the right half where it would split.",
            },
            GalleryStateSpec {
                id: "group-inactive",
                label: "Group Row",
                description: "A split group drawn as one row in the sidebar while another tab is on screen.",
            },
            GalleryStateSpec {
                id: "glance-open",
                label: "Glance Open",
                description: "A link previewed in Glance over the shrunken page, with close, expand and split buttons.",
            },
            GalleryStateSpec {
                id: "glance-opening",
                label: "Glance Opening",
                description: "Glance part-way through its open animation, growing from the link.",
            },
        ],
    },
    GallerySectionSpec {
        id: "layouts",
        title: "Compact, media & toasts",
        phase: 4,
        icon: "float",
        summary: "Compact mode with the sidebar hidden and revealed, media controls, the download animation and toasts.",
        states: &[
            GalleryStateSpec {
                id: "compact-hidden",
                label: "Compact Hidden",
                description: "Compact mode: the page card fills the window and the sidebar is hidden.",
            },
            GalleryStateSpec {
                id: "compact-revealed",
                label: "Compact Revealed",
                description: "Compact mode with the sidebar slid out over the page.",
            },
            GalleryStateSpec {
                id: "compact-toolbar",
                label: "Compact Toolbar",
                description: "Multiple toolbars with only the top toolbar hidden by compact mode.",
            },
            GalleryStateSpec {
                id: "compact-floating-topbar",
                label: "Floating Top Bar",
                description: "Multiple toolbars in compact mode with the floating Liquid Glass top bar revealed over the page.",
            },
            GalleryStateSpec {
                id: "compact-single-topbar",
                label: "Floating Single Top Bar",
                description: "Single-toolbar compact mode with the floating top-right Liquid Glass split-pill revealed over the page.",
            },
            GalleryStateSpec {
                id: "compact-floating-collapsed",
                label: "Floating Collapsed Rail",
                description: "Compact mode with both the floating Liquid Glass top bar and the right-aligned collapsed tab rail revealed as vertical Liquid Glass islands.",
            },
            GalleryStateSpec {
                id: "media-playing",
                label: "Media Playing",
                description: "Media controls at the foot of the sidebar for a background tab.",
            },
            GalleryStateSpec {
                id: "media-expanded",
                label: "Media Hovered",
                description: "Hovered media controls showing title, artist, picture-in-picture and progress.",
            },
            GalleryStateSpec {
                id: "media-paused-muted",
                label: "Media Paused",
                description: "Paused and muted media with the controls expanded.",
            },
            GalleryStateSpec {
                id: "media-with-notification",
                label: "Media + Notice",
                description: "Media controls together with the sidebar notification card.",
            },
            GalleryStateSpec {
                id: "download-arc",
                label: "Download Arc",
                description: "A download icon mid-flight on its arc into the library button.",
            },
            GalleryStateSpec {
                id: "toast",
                label: "Toast",
                description: "Zendia's \"Copied to the clipboard.\" toast at the top corner of the page.",
            },
            GalleryStateSpec {
                id: "toast-action",
                label: "Toast + Action",
                description: "A toast with an Undo button.",
            },
            GalleryStateSpec {
                id: "toasts-stacked",
                label: "Stacked Toasts",
                description: "Two toasts stacked.",
            },
        ],
    },
    GallerySectionSpec {
        id: "vim-statusline",
        title: "Vim statusline & which-key",
        phase: 5,
        icon: "keyboard",
        summary: "Pip, Duo and Drop in every mode, per-mode window tint, typed keys and counts, announcements, shrunk badge, and which-key popups.",
        states: &[
            GalleryStateSpec {
                id: "normal-pending",
                label: "NORMAL 3g",
                description: "NORMAL mode (green) with count 3, pending key g, and the goto which-key popup.",
            },
            GalleryStateSpec {
                id: "insert",
                label: "INSERT",
                description: "INSERT mode (pink), Pip standing up like a text cursor, and pink window frame tint.",
            },
            GalleryStateSpec {
                id: "visual",
                label: "VISUAL",
                description: "VISUAL mode (purple), Pip stretched out like a selection, and purple window frame tint.",
            },
            GalleryStateSpec {
                id: "explorer",
                label: "EXPLORER",
                description: "EXPLORER mode (amber), Pip peeking from behind the sidebar, and amber window frame tint.",
            },
            GalleryStateSpec {
                id: "toolbar",
                label: "TOOLBAR",
                description: "TOOLBAR mode (blue), Pip hanging under the toolbar, and blue window frame tint.",
            },
            GalleryStateSpec {
                id: "window",
                label: "WINDOW",
                description: "WINDOW mode (orange), Pip split into two panes, and orange window frame tint.",
            },
            GalleryStateSpec {
                id: "library",
                label: "LIBRARY",
                description: "LIBRARY mode (teal), Pip sitting on its shelf, and teal window frame tint.",
            },
            GalleryStateSpec {
                id: "duo",
                label: "Duo",
                description: "Duo chosen as the mascot, in VISUAL mode.",
            },
            GalleryStateSpec {
                id: "drop",
                label: "Drop",
                description: "Drop chosen as the mascot, in LIBRARY mode.",
            },
            GalleryStateSpec {
                id: "shrunk",
                label: "Shrunk Badge",
                description: "Resting shrunk corner badge after the quiet timeout (zendia.statusline.show = shrink).",
            },
            GalleryStateSpec {
                id: "which-key-leader",
                label: "Which-Key Leader",
                description: "Which-key helix popup after <Space> showing sorted mappings and colored +group entries.",
            },
            GalleryStateSpec {
                id: "which-key-subgroup",
                label: "Subgroup +ai",
                description: "Which-key subgroup popup after <Space> a (SPC » a +ai) with the mascot dodging clear.",
            },
            GalleryStateSpec {
                id: "which-key-all",
                label: "All Keymaps",
                description: "Scrollable all-keymaps view (<leader>?) listing every top-level binding in NORMAL mode.",
            },
            GalleryStateSpec {
                id: "announcement",
                label: "Announcement",
                description: "Transient announcement pill shown beside the mascot in the statusline.",
            },
            GalleryStateSpec {
                id: "ducked",
                label: "Scroll Ducked",
                description: "Statusline ducked down and faded while the page scrolls.",
            },
        ],
    },
    GallerySectionSpec {
        id: "vim-focus",
        title: "Vim focus & window",
        phase: 5,
        icon: "keyboard",
        summary: "Explorer cursor and selection over sidebar rows, jump hint labels, toolbar focus, and window mode over split panes.",
        states: &[
            GalleryStateSpec {
                id: "explorer-tab",
                label: "Explorer: Tab",
                description: "EXPLORER blue cursor ring over a vertical tab row in the sidebar.",
            },
            GalleryStateSpec {
                id: "explorer-selection",
                label: "Explorer: Selection",
                description: "EXPLORER cursor combined with VISUAL purple multi-row selection.",
            },
            GalleryStateSpec {
                id: "explorer-folder",
                label: "Explorer: Folder",
                description: "EXPLORER blue cursor ring resting on a sidebar folder row.",
            },
            GalleryStateSpec {
                id: "explorer-split-group",
                label: "Explorer: Split Row",
                description: "EXPLORER blue cursor ring over a split-group row in the sidebar.",
            },
            GalleryStateSpec {
                id: "hints-sidebar",
                label: "Hint Labels",
                description: "Jump hint labels assigned across essentials, pinned tabs, folders, and normal tabs.",
            },
            GalleryStateSpec {
                id: "hints-narrowed",
                label: "Hints Narrowed",
                description: "Two-letter hint labels narrowed after typing prefix \"a\".",
            },
            GalleryStateSpec {
                id: "toolbar-button",
                label: "Toolbar: Button",
                description: "TOOLBAR yellow cursor ring over a toolbar icon button.",
            },
            GalleryStateSpec {
                id: "toolbar-urlbar",
                label: "Toolbar: URL Bar",
                description: "TOOLBAR yellow pill cursor ring around the sidebar address bar.",
            },
            GalleryStateSpec {
                id: "window-grid",
                label: "Window: 3-Pane Grid",
                description: "Numbered pane chips and WINDOW orange active ring over a three-pane split grid.",
            },
            GalleryStateSpec {
                id: "window-landing",
                label: "Window: Landing Labels",
                description: "Window mode carry state showing pane-side and outer split-edge landing labels.",
            },
        ],
    },
    GallerySectionSpec {
        id: "vim-pickers",
        title: "Vim Pickers & Region",
        phase: 5,
        icon: "screenshot",
        summary: "Zendia Vim picker modal (list with sections, filtered, grid with dimmed tiles, empty) and full-page crosshair region picker.",
        states: &[
            GalleryStateSpec {
                id: "tabs-list",
                label: "Tabs List",
                description: "Tabs picker in list layout with Open Tabs, Pinned, and Essentials sections, key badges, and active cursor.",
            },
            GalleryStateSpec {
                id: "tabs-filtered",
                label: "List Filtered",
                description: "Tabs list picker filtered by typed text showing only matching items.",
            },
            GalleryStateSpec {
                id: "agents-grid",
                label: "Agents Grid",
                description: "Agents picker in 3-column grid layout with icon plates and dimmed uninstalled items.",
            },
            GalleryStateSpec {
                id: "empty-filter",
                label: "Empty Filter",
                description: "Picker empty state when no items match the typed filter query.",
            },
            GalleryStateSpec {
                id: "region-idle",
                label: "Region Idle",
                description: "Full-page crosshair region picker overlay with instruction banner.",
            },
            GalleryStateSpec {
                id: "region-dragging",
                label: "Region Dragging",
                description: "Active accent-bordered region selection cutout over the dimmed page.",
            },
            GalleryStateSpec {
                id: "vim-disabled",
                label: "Vim Mode Off",
                description: "Vim mode disabled — picker and region picker surfaces stay hidden and gated.",
            },
        ],
    },
    GallerySectionSpec {
        id: "agent-panel",
        title: "Side Panels & Agent",
        phase: 6,
        icon: "agent",
        summary: "Float/Slide/Split dock host, Markdown & tables, working ring, model card, instructions, and confirmations.",
        states: &[
            GalleryStateSpec {
                id: "conversation-float",
                label: "Conversation · Float",
                description: "Floating glass agent panel with folded steps, Markdown, code block, interactive table, and confirmation.",
            },
            GalleryStateSpec {
                id: "empty-float",
                label: "Empty · Float",
                description: "Empty floating panel with Claude Code emblem, prompt suggestions, and composer.",
            },
            GalleryStateSpec {
                id: "drop-actions",
                label: "Drop Actions",
                description: "A sidebar tab over the agent: dashed drop outline and the actions card (Summarize Page, Key Points, Translate Page) with Summarize Page hovered.",
            },
            GalleryStateSpec {
                id: "mention-picker",
                label: "Mention Picker",
                description: "Typing @ lists the tabs: this tab first, one held by another agent and one unloaded.",
            },
            GalleryStateSpec {
                id: "mention-chips",
                label: "Mention Chips",
                description: "Two tabs mentioned in a draft, highlighted in the text and shown as chips, one held by another agent.",
            },
            GalleryStateSpec {
                id: "mention-sent",
                label: "Mentions Sent",
                description: "A sent request with mentions: the names highlighted and a chip that goes to each tab.",
            },
            GalleryStateSpec {
                id: "split-layout",
                label: "Split Layout",
                description: "Side panel docked in-flow beside the narrowed page card with 8px gap.",
            },
            GalleryStateSpec {
                id: "slide-handle",
                label: "Slide · Edge Handle",
                description: "Closed Slide-mode panel showing the agent-colored edge handle and Chat button dot.",
            },
            GalleryStateSpec {
                id: "working-state",
                label: "Working & Streaming",
                description: "Active streaming reply with 8-dash Skia working ring, rolling status text, and Stop button.",
            },
            GalleryStateSpec {
                id: "closed-pill",
                label: "Closed · Working Pill",
                description: "Panel closed while the agent works, showing the floating bottom pill and Chat button dot.",
            },
            GalleryStateSpec {
                id: "model-card",
                label: "Model & Effort Card",
                description: "Floating glass popover with color-coded effort slider and context window selector.",
            },
            GalleryStateSpec {
                id: "model-card-list",
                label: "Model Card · List",
                description: "Searchable grouped model list sub-view with capability badges and detail bar.",
            },
            GalleryStateSpec {
                id: "instructions-empty",
                label: "Instructions · Empty",
                description: "Full-panel Agent instructions overlay in its empty state.",
            },
            GalleryStateSpec {
                id: "instructions-populated",
                label: "Instructions · Cards",
                description: "Agent instructions overlay with switchable cards, file tile, and guideline editor.",
            },
            GalleryStateSpec {
                id: "declared-page-and-media",
                label: "Declared UI & Media",
                description: "Native DeclaredUi card, challenge button, staged attachment, and media compatibility warning.",
            },
            GalleryStateSpec {
                id: "service-down",
                label: "AgentServer Down",
                description: "AgentServer stopped callout with Retry button while preserving the conversation trace.",
            },
            GalleryStateSpec {
                id: "no-agents",
                label: "No Agent Installed",
                description: "No coding agent on this computer: what to install, and Look again.",
            },
        ],
    },
    GallerySectionSpec {
        id: "agents-panel",
        title: "Agents Panel",
        phase: 7,
        icon: "agents",
        summary: "Cross-window agent roster grouped by urgency, inline permission cards, stop/peek/dismiss, and Agents badge.",
        states: &[
            GalleryStateSpec {
                id: "populated-float",
                label: "Populated · Float",
                description: "Left floating Agents panel with NEEDS YOU, WORKING, FINISHED, IDLE groups and amber badge.",
            },
            GalleryStateSpec {
                id: "split-layout",
                label: "Split Layout",
                description: "Agents roster docked in Split mode beside the narrowed page card.",
            },
            GalleryStateSpec {
                id: "empty",
                label: "Empty Roster",
                description: "Agents panel empty state ('No agents at work') with quick New chat trigger.",
            },
            GalleryStateSpec {
                id: "service-down",
                label: "AgentServer Down",
                description: "AgentServer unavailable banner in the Agents panel while preserving the roster.",
            },
            GalleryStateSpec {
                id: "with-agent-panel",
                label: "Beside Agent Panel",
                description: "Agents panel on the left and the agent panel on the right, open at the same time.",
            },
            GalleryStateSpec {
                id: "both-right",
                label: "Both Right",
                description: "Agents panel swapped to the right, sitting next to the agent panel instead of over it.",
            },
        ],
    },
    GallerySectionSpec {
        id: "background-tabs",
        title: "Background Tabs",
        phase: 7,
        icon: "tabs",
        summary: "Floating regular-view Liquid Glass workspace separating Agent Tabs (by agent and run) from My Background Tabs.",
        states: &[
            GalleryStateSpec {
                id: "agent-driving",
                label: "Agent Driving",
                description: "Floating regular view with Agent Tabs grouped by agent/run, separated My Background Tabs, and active agent control glow.",
            },
            GalleryStateSpec {
                id: "user-tab",
                label: "My Background Tab",
                description: "User-created background tab selected with audio mute control and My Background Tab ownership pill.",
            },
            GalleryStateSpec {
                id: "sleeping-tab",
                label: "Sleeping Tab",
                description: "Unloaded background tab showing RAM-safe Wake card without auto-spawning WebContent.",
            },
            GalleryStateSpec {
                id: "rail-collapsed",
                label: "Rail Collapsed",
                description: "Full-width floating regular view with collapsed rail and compact top-bar tab pill.",
            },
            GalleryStateSpec {
                id: "empty",
                label: "Empty State",
                description: "Zero background tabs state with direct URL/search box to create a user background tab.",
            },
        ],
    },
    GallerySectionSpec {
        id: "webchat",
        title: "Web Chat",
        phase: 8,
        icon: "web-chat",
        summary: "Native web chat dock with 8-site strip, custom site bar, accounts menu, Ask submenu, and dictation state.",
        states: &[
            GalleryStateSpec {
                id: "panel-float",
                label: "Float · Site Strip",
                description: "Floating Web chat panel with header actions, 8-site brand strip, loading bar, and waiting emblem.",
            },
            GalleryStateSpec {
                id: "panel-split",
                label: "Split Layout",
                description: "Web chat panel docked in Split mode beside the narrowed page card.",
            },
            GalleryStateSpec {
                id: "account-menu",
                label: "Accounts Menu",
                description: "Accounts dropdown showing Account 1, shared browser cookie note, and login refresh.",
            },
            GalleryStateSpec {
                id: "add-site",
                label: "Add Custom Site",
                description: "Inline custom chat site URL entry bar toggled from the site strip's + button.",
            },
            GalleryStateSpec {
                id: "ask-submenu",
                label: "Ask Context Menu",
                description: "Tab context menu with the 'Ask ChatGPT About This Tab' prompts submenu.",
            },
            GalleryStateSpec {
                id: "dictation",
                label: "Dictation Listening",
                description: "Voice dictation listening indicator and pending Ask prompt notice inside the Web chat panel.",
            },
            GalleryStateSpec {
                id: "replying-put-back",
                label: "Replying & Put-Back",
                description: "Live replying pulse on ChatGPT, unseen reply badge on Claude, and Put the reply back header button.",
            },
            GalleryStateSpec {
                id: "unseen-toolbar",
                label: "Unseen Toolbar Dot",
                description: "Closed Web chat panel with an unseen Claude reply dot on the Web chat toolbar button.",
            },
            GalleryStateSpec {
                id: "drop-files",
                label: "Drop Files",
                description: "Files hovering over ChatGPT with dashed site-accent drop frame, Liquid Glass attach hint, and drag ghost pill.",
            },
            GalleryStateSpec {
                id: "drop-image",
                label: "Drop Image",
                description: "Image hovering over Claude with dashed terracotta drop frame, Liquid Glass image-attach hint, and drag ghost pill.",
            },
            GalleryStateSpec {
                id: "drop-actions",
                label: "Drop Actions",
                description: "Text from a page over ChatGPT: the drop actions card lists Explain, Summarize, Translate and Add to every site, with Summarize hovered.",
            },
        ],
    },
    GallerySectionSpec {
        id: "library",
        title: "Library",
        phase: 9,
        icon: "library",
        summary: "Library shell, section rail, search and filter bar, History and Bookmarks sections, keyboard layer, and open slide motion.",
        states: &[
            GalleryStateSpec {
                id: "history",
                label: "History",
                description: "Library open on History with Today's visits, search box, Filter button, and section rail.",
            },
            GalleryStateSpec {
                id: "history-search",
                label: "Search Filtered",
                description: "History section filtered by the search query \"Design\".",
            },
            GalleryStateSpec {
                id: "history-filters",
                label: "Filter Panel",
                description: "Slide-down filter panel open with time range, sort order, and source chips.",
            },
            GalleryStateSpec {
                id: "history-empty",
                label: "Empty",
                description: "History section empty state when no visits are recorded.",
            },
            GalleryStateSpec {
                id: "vim-focus",
                label: "Vim Focus",
                description: "LIBRARY input mode with teal cursor ring, focused search box, teal mascot, and frame tint.",
            },
            GalleryStateSpec {
                id: "right-side",
                label: "Right Side",
                description: "Library anchored to the right sidebar edge with mirrored rail and page card pushed left.",
            },
            GalleryStateSpec {
                id: "mid-open",
                label: "Mid-Open Slide",
                description: "Library frozen partway (55%) through its open slide animation with the page card moving aside.",
            },
            GalleryStateSpec {
                id: "bookmarks",
                label: "Bookmarks",
                description: "The bookmark manager on the toolbar folder: folder tree with its gliding glass lens, rows that lift, drag a row to reorder or onto a folder, Edit opens the glass editor.",
            },
            GalleryStateSpec {
                id: "bookmarks-nested",
                label: "Bookmarks · Nested",
                description: "A user folder with a subfolder, its rename and remove buttons on hover.",
            },
            GalleryStateSpec {
                id: "bookmarks-empty-folder",
                label: "Bookmarks · Empty Folder",
                description: "An empty folder's duotone empty state.",
            },
            GalleryStateSpec {
                id: "bookmarks-empty",
                label: "Bookmarks · None Yet",
                description: "No bookmarks at all: how to add one.",
            },
        ],
    },
    GallerySectionSpec {
        id: "library-spaces",
        title: "Library · Spaces",
        phase: 9,
        icon: "spaces",
        summary: "Library Spaces cards (inline rename, tab drag, menu, scroll) and Space routing rules & editor.",
        states: &[
            GalleryStateSpec {
                id: "spaces-two",
                label: "Spaces · Two Cards",
                description: "Two workspace cards (Space and Research) with tabs, divider, move handle, ... menu, and + button.",
            },
            GalleryStateSpec {
                id: "spaces-scrolled",
                label: "Spaces · Scrolled",
                description: "Five workspace cards scrolled horizontally inside the Spaces strip.",
            },
            GalleryStateSpec {
                id: "spaces-renaming",
                label: "Spaces · Renaming",
                description: "Inline rename input active on the Space card with the teal focus ring.",
            },
            GalleryStateSpec {
                id: "spaces-dragging",
                label: "Spaces · Tab Drag",
                description: "Dragging a tab between workspace cards with floating ghost pill and accent drop indicator.",
            },
            GalleryStateSpec {
                id: "spaces-menu",
                label: "Spaces · Card Menu",
                description: "Card `...` actions menu open with rename, icon, theme, unload, clear, create, delete, and routing entries.",
            },
            GalleryStateSpec {
                id: "routing-rules",
                label: "Routing · Rules",
                description: "Space routing rules list with search bar, match types, target spaces, and external-links footer.",
            },
            GalleryStateSpec {
                id: "routing-empty",
                label: "Routing · Empty",
                description: "Empty state when no space routing rules have been configured yet.",
            },
            GalleryStateSpec {
                id: "routing-adding",
                label: "Routing · Add Rule",
                description: "New route form with Contains / Is Exactly / RegEx chips, URL pattern input, and space picker.",
            },
            GalleryStateSpec {
                id: "routing-invalid-regex",
                label: "Routing · Invalid Regex",
                description: "Editing a regex rule with an invalid pattern showing the error border, message, and disabled Save button.",
            },
        ],
    },
    GallerySectionSpec {
        id: "library-media",
        title: "Library · Downloads & Media",
        phase: 9,
        icon: "downloads",
        summary: "Library Downloads (empty, mixed states, filtered), Media opt-in and local thumbnail grid, and the full-size Media Preview overlay.",
        states: &[
            GalleryStateSpec {
                id: "downloads-empty",
                label: "Downloads · Empty",
                description: "Library open on Downloads with no downloads present.",
            },
            GalleryStateSpec {
                id: "downloads-mixed",
                label: "Downloads · Mixed",
                description: "Day-grouped downloads showing in-progress, paused, completed image thumbnail, completed PDF, failed, cancelled, and missing file states.",
            },
            GalleryStateSpec {
                id: "downloads-filtered",
                label: "Downloads · Filtered",
                description: "Downloads filtered by the search query \"nightly\" matching both URL and filename.",
            },
            GalleryStateSpec {
                id: "details-active-segments",
                label: "Details · 8 Segments",
                description: "Download Details popover open on an 8-connection segmented transfer with dynamic tail splits and 60s throughput sparkline.",
            },
            GalleryStateSpec {
                id: "details-paused",
                label: "Details · Paused",
                description: "Download Details popover on a paused 4-segment download showing saved .zdl.part progress, ETag/If-Range validators, and Resume / Start over.",
            },
            GalleryStateSpec {
                id: "details-waiting-retry",
                label: "Details · Waiting Retry",
                description: "Download Details popover during Retry-After backoff showing live countdown, learned per-host cap (2 / 8), and retry log.",
            },
            GalleryStateSpec {
                id: "details-verified",
                label: "Details · Verified",
                description: "Download Details popover on a completed multi-connection download with verified SHA-256 checksum badge and Open Folder.",
            },
            GalleryStateSpec {
                id: "details-damaged",
                label: "Details · Damaged",
                description: "Download Details popover on a Damaged download after SHA-256 mismatch, preserving the file on disk and offering Start over.",
            },
            GalleryStateSpec {
                id: "details-endless",
                label: "Details · Live Stream",
                description: "Download Details popover on an endless live audio stream with animated stream bar and 'Stop and keep' replacing Pause.",
            },
            GalleryStateSpec {
                id: "media-empty",
                label: "Media · Empty",
                description: "Media section opt-in card ('Your Media in the Library') floating over the tiled skeleton backdrop.",
            },
            GalleryStateSpec {
                id: "media-grid",
                label: "Media · Grid",
                description: "3-column grid of local PNG image thumbnails and a video tile with play badge and duration pill.",
            },
            GalleryStateSpec {
                id: "media-preview",
                label: "Media · Preview",
                description: "Full-size media preview overlay open on a local PNG image at POPUP_OVERLAY_LEVEL.",
            },
            GalleryStateSpec {
                id: "media-preview-next",
                label: "Media · Preview (Next)",
                description: "Media preview stepped forward with the right arrow onto the video item.",
            },
        ],
    },
    GallerySectionSpec {
        id: "managing",
        title: "Managing downloads",
        phase: 15,
        icon: "downloads",
        summary: "Adding (address, batch, links, duplicates), properties, queues with schedules and quotas, multi-select, filters and server flags.",
        states: &[
            GalleryStateSpec {
                id: "manage-rows",
                label: "Rows",
                description: "Rows with server flags in several queues and categories.",
            },
            GalleryStateSpec {
                id: "manage-selected",
                label: "Selected",
                description: "Three rows selected; the bulk bar slid up with pause, resume, remove, delete files and queues.",
            },
            GalleryStateSpec {
                id: "manage-filters",
                label: "Filters",
                description: "The filter popover with status, category and queue groups.",
            },
            GalleryStateSpec {
                id: "manage-queues",
                label: "Queues",
                description: "The Queues view: a scheduled night queue that wakes the computer, a queue over its data quota.",
            },
            GalleryStateSpec {
                id: "manage-properties",
                label: "Properties",
                description: "The properties sheet of a running download with its finish actions.",
            },
            GalleryStateSpec {
                id: "manage-add-info",
                label: "Add · Info",
                description: "The add dialog after the server answered: name, size, type, server and its flag, category, folder.",
            },
            GalleryStateSpec {
                id: "manage-add-probing",
                label: "Add · Checking",
                description: "The add dialog while the server is asked.",
            },
            GalleryStateSpec {
                id: "manage-add-batch",
                label: "Add · Batch",
                description: "A batch pattern expanding to 120 addresses.",
            },
            GalleryStateSpec {
                id: "manage-add-list",
                label: "Add · Links",
                description: "Links found in pasted text.",
            },
            GalleryStateSpec {
                id: "manage-add-duplicate",
                label: "Add · Duplicate",
                description: "The address is already in the list: download again, open it, or cancel.",
            },
            GalleryStateSpec {
                id: "manage-archives",
                label: "Archives",
                description: "Finished archives: extracting, testing, damaged, locked, waiting for a part, extracted.",
            },
            GalleryStateSpec {
                id: "manage-archive-password",
                label: "Password",
                description: "The sheet that asks for a locked archive's password.",
            },
            GalleryStateSpec {
                id: "manage-grabber",
                label: "Grabber",
                description: "The link grabber: a split set being looked up (one offline), a GitHub release, a folder being listed.",
            },
            GalleryStateSpec {
                id: "manage-grabber-zip",
                label: "Grabber · ZIP",
                description: "Choosing files inside a ZIP on a server; one needs 7-Zip.",
            },
            GalleryStateSpec {
                id: "manage-grabber-cnl",
                label: "Click'n'Load",
                description: "A page sent links with Click'n'Load; nothing is added before the answer.",
            },
            GalleryStateSpec {
                id: "manage-video-resolving",
                label: "Video · Asking",
                description: "The video panel while yt-dlp looks at the address.",
            },
            GalleryStateSpec {
                id: "manage-video-ready",
                label: "Video",
                description: "Quality picks with sizes, every format, subtitles, a part, post-processing and the file name.",
            },
            GalleryStateSpec {
                id: "manage-video-playlist",
                label: "Video · Playlist",
                description: "A playlist's entries with ticks; each ticked one becomes a download.",
            },
            GalleryStateSpec {
                id: "manage-video-in-mix",
                label: "Video · In a Mix",
                description: "A video opened from a playlist (a YouTube Mix): the video first, the playlist offered beside it.",
            },
            GalleryStateSpec {
                id: "manage-video-in-mix-list",
                label: "Video · In a Mix, whole list",
                description: "The same panel switched to the whole playlist, with Tick all / Tick none.",
            },
            GalleryStateSpec {
                id: "manage-video-failed",
                label: "Video · Failed",
                description: "yt-dlp could not read the address and says why.",
            },
            GalleryStateSpec {
                id: "manage-video-button",
                label: "Video button",
                description: "The Liquid Glass download button over a video in the page, with its quality badge.",
            },
            GalleryStateSpec {
                id: "manage-video-button-menu",
                label: "Video button · Menu",
                description: "The download button with its Liquid Glass quality and audio format menu open.",
            },
            GalleryStateSpec {
                id: "manage-video-button-drm",
                label: "Video button · DRM",
                description: "Over a copy-protected video the button says it can't be saved.",
            },
            GalleryStateSpec {
                id: "downloads-videos",
                label: "Video rows",
                description: "Video downloads: fetched by the engine, a live recording by yt-dlp, finished.",
            },
        ],
    },
    GallerySectionSpec {
        id: "torrents",
        title: "Torrents",
        phase: 14,
        icon: "downloads",
        summary: "Torrent rows in the library, torrent details (overview, files, peers, trackers, pieces), and the torrent add dialog.",
        states: &[
            GalleryStateSpec {
                id: "downloads-torrents",
                label: "Torrents",
                description: "Torrent rows: downloading with peers, seeding with its ratio, getting the file list, stopped at a ratio limit, paused.",
            },
            GalleryStateSpec {
                id: "details-torrent",
                label: "Torrent · Overview",
                description: "Torrent details on a seeding torrent: progress, ratio, peers, speeds, seeding time and actions.",
            },
            GalleryStateSpec {
                id: "details-torrent-files",
                label: "Torrent · Files",
                description: "Torrent files with their progress and ticks, one file skipped.",
            },
            GalleryStateSpec {
                id: "details-torrent-peers",
                label: "Torrent · Peers",
                description: "Connected and known peers with their clients, connection flags and amounts.",
            },
            GalleryStateSpec {
                id: "details-torrent-trackers",
                label: "Torrent · Trackers",
                description: "Trackers with their status under the HTTPS-only tracker policy.",
            },
            GalleryStateSpec {
                id: "details-torrent-pieces",
                label: "Torrent · Pieces",
                description: "The pieces map, with the gap of the skipped file.",
            },
            GalleryStateSpec {
                id: "torrent-add-loading",
                label: "Add Torrent · Loading",
                description: "The add dialog while a magnet's file list comes in from peers.",
            },
            GalleryStateSpec {
                id: "torrent-add-ready",
                label: "Add Torrent · Files",
                description: "The add dialog with the file tree, sizes, ticks, folder and options.",
            },
            GalleryStateSpec {
                id: "torrent-add-failed",
                label: "Add Torrent · Failed",
                description: "The add dialog when the torrent cannot be read.",
            },
        ],
    },
    GallerySectionSpec {
        id: "onboarding",
        title: "Onboarding",
        phase: 10,
        icon: "whats-new",
        summary: "The first run, played for real with pretend browsers, agents and sites: nothing it does leaves the gallery.",
        states: &[
            GalleryStateSpec {
                id: "hello",
                label: "Hello",
                description: "The drop falls into the valley and says hello. Press it to go on.",
            },
            GalleryStateSpec {
                id: "name",
                label: "Name",
                description: "A name for the space, typed into the drop.",
            },
            GalleryStateSpec {
                id: "light",
                label: "Light",
                description: "The drop is the sun: sideways changes the colours, low is night. Press it to keep them.",
            },
            GalleryStateSpec {
                id: "move",
                label: "Move in",
                description: "The browsers on this computer, to bring things over from.",
            },
            GalleryStateSpec {
                id: "move-none",
                label: "Move in · none",
                description: "No other browser was found, so there are only files.",
            },
            GalleryStateSpec {
                id: "apps",
                label: "Sites",
                description: "Sites drift by, to be caught for the sidebar.",
            },
            GalleryStateSpec {
                id: "ready",
                label: "Ready",
                description: "Everything’s set up: start, or be shown around.",
            },
            GalleryStateSpec {
                id: "apps-left",
                label: "Sites \u{b7} left",
                description: "The same with the sidebar on the left, where the valley stands the other way round.",
            },
            GalleryStateSpec {
                id: "ads",
                label: "Ads",
                description: "A page full of ads, to wipe clean with the drop.",
            },
            GalleryStateSpec {
                id: "agent",
                label: "Agent",
                description: "The agent’s panel, with something to ask it for.",
            },
            GalleryStateSpec {
                id: "agent-many",
                label: "Agent · two",
                description: "Two agents are installed, to choose from.",
            },
            GalleryStateSpec {
                id: "agent-none",
                label: "Agent · none",
                description: "No agent is installed: how to get one.",
            },
            GalleryStateSpec {
                id: "command",
                label: "Command bar",
                description: "Everything the browser can do, by name.",
            },
            GalleryStateSpec {
                id: "keys",
                label: "Keys",
                description: "Whether to see Vim mode at all, or go on.",
            },
            GalleryStateSpec {
                id: "end",
                label: "The way in",
                description: "The valley with everyone home, then the address bar and the browser behind it.",
            },
        ],
    },
    GallerySectionSpec {
        id: "spaces-editing",
        title: "Spaces Editing",
        phase: 11,
        icon: "appearance",
        summary: "Space creation form in the sidebar, gradient generator color pad with presets/wave/texture dial, and horizontal space swipe.",
        states: &[
            GalleryStateSpec {
                id: "create-empty",
                label: "Create · Empty",
                description: "Sidebar space creation form in its initial empty state with dashed icon button and Theme... button.",
            },
            GalleryStateSpec {
                id: "create-filled",
                label: "Create · Filled",
                description: "Space creation form filled with name, sparkles icon, and live custom gradient backdrop (the container row stays hidden until containers isolate).",
            },
            GalleryStateSpec {
                id: "gradient-empty",
                label: "Gradient · Empty",
                description: "Gradient generator popup open with no dots placed ('Click to add a color'), scheme toggles, presets, wave slider, and texture dial.",
            },
            GalleryStateSpec {
                id: "gradient-one-dot",
                label: "Gradient · 1 Dot",
                description: "Gradient generator with a single dot placed on the pad live-updating the space backdrop.",
            },
            GalleryStateSpec {
                id: "gradient-two-dots",
                label: "Gradient · 2 Dots",
                description: "Gradient generator with two complementary dots interpolated in OKLab space.",
            },
            GalleryStateSpec {
                id: "gradient-three-dots",
                label: "Gradient · 3 Dots",
                description: "Gradient generator with three analogous dots, wave opacity slider, and active grain texture dial.",
            },
            GalleryStateSpec {
                id: "gradient-presets",
                label: "All Presets",
                description: "All seven gradient preset pages (Vivid, Pastel, Deep, and Monochrome) clickable for live backdrop preview.",
            },
            GalleryStateSpec {
                id: "swipe-between",
                label: "Swipe · Spaces",
                description: "Horizontal sidebar swipe mid-gesture between Space and Work with blended backdrop and target space cue.",
            },
            GalleryStateSpec {
                id: "swipe-add-space",
                label: "Swipe · Add Space",
                description: "Horizontal swipe past the last space revealing the radial edge glow and circular + progress badge.",
            },
        ],
    },
    GallerySectionSpec {
        id: "extensions-menu",
        title: "Extensions Menu",
        phase: 13,
        icon: "extension",
        summary: "The extensions button and its menu listing every installed extension, uBlock Origin among them.",
        states: &[
            GalleryStateSpec {
                id: "menu",
                label: "Menu",
                description: "Extensions menu open with uBlock Origin in it, not pinned to the toolbar.",
            },
            GalleryStateSpec {
                id: "pinned",
                label: "Pinned",
                description: "uBlock Origin pinned, so its own button shows in the toolbar beside the extensions button.",
            },
            GalleryStateSpec {
                id: "row-menu",
                label: "Row Menu",
                description: "uBlock Origin's options: pin to the toolbar, manage, remove.",
            },
            GalleryStateSpec {
                id: "off",
                label: "Off Here",
                description: "uBlock Origin is off on the site in front: its row says so and its icon rests.",
            },
            GalleryStateSpec {
                id: "sites",
                label: "Websites",
                description: "The websites uBlock Origin may run on: every one but a few, with an exception under one of them.",
            },
            GalleryStateSpec {
                id: "sites-only",
                label: "Only Some Websites",
                description: "uBlock Origin runs only on the websites listed.",
            },
            GalleryStateSpec {
                id: "sites-empty",
                label: "No Websites Yet",
                description: "Only some websites, with none listed.",
            },
            GalleryStateSpec {
                id: "paused",
                label: "Paused",
                description: "ExtensionServer is stopped, so extensions show as paused.",
            },
            GalleryStateSpec {
                id: "empty",
                label: "No Extensions",
                description: "The menu with no extensions installed.",
            },
            GalleryStateSpec {
                id: "button",
                label: "Button Only",
                description: "The toolbar with the extensions button and no uBlock button, menu closed.",
            },
        ],
    },
    GallerySectionSpec {
        id: "page-dialogs",
        title: "Page Dialogs",
        phase: 14,
        icon: "warning",
        summary: "What pages ask of the user: alert, confirm, prompt, Leave page?, other applications, pickers, tooltips.",
        states: &[
            GalleryStateSpec {
                id: "alert",
                label: "Alert",
                description: "alert() from the page: the site says, OK only.",
            },
            GalleryStateSpec {
                id: "block-offer",
                label: "Alert · Block Offer",
                description: "A second dialog within 3 s offers \"Don't allow example.org to prompt you again\".",
            },
            GalleryStateSpec {
                id: "focus-offer",
                label: "Alert · Background Tab",
                description: "A dialog from a tab in the background offers to let the site bring its tab forward.",
            },
            GalleryStateSpec {
                id: "confirm",
                label: "Confirm",
                description: "confirm(): Cancel and OK.",
            },
            GalleryStateSpec {
                id: "prompt",
                label: "Prompt",
                description: "prompt() with its default text selected in the field.",
            },
            GalleryStateSpec {
                id: "leave",
                label: "Leave Page?",
                description: "beforeunload: Stay on page and Leave page.",
            },
            GalleryStateSpec {
                id: "external",
                label: "Open Application",
                description: "A mailto: link asks before Thunderbird opens it, with Always allow.",
            },
            GalleryStateSpec {
                id: "color",
                label: "Colour Picker",
                description: "<input type=color>: palette, saturation and value, hue and hex.",
            },
            GalleryStateSpec {
                id: "date",
                label: "Date Picker",
                description: "<input type=date> with min and max, today and the value marked.",
            },
            GalleryStateSpec {
                id: "month",
                label: "Month Picker",
                description: "<input type=month>: the year's months.",
            },
            GalleryStateSpec {
                id: "week",
                label: "Week Picker",
                description: "<input type=week>: ISO weeks from Monday with week numbers.",
            },
            GalleryStateSpec {
                id: "time",
                label: "Time Picker",
                description: "<input type=time> with seconds.",
            },
            GalleryStateSpec {
                id: "datetime",
                label: "Date and Time",
                description: "<input type=datetime-local>: calendar, time and Done.",
            },
            GalleryStateSpec {
                id: "print",
                label: "Print",
                description: "The print dialog: the preview of the sheets, Save to PDF, orientation, pages, colour, More settings.",
            },
            GalleryStateSpec {
                id: "print-printer",
                label: "Print · Printer",
                description: "Printing to a CUPS printer: copies and landscape.",
            },
            GalleryStateSpec {
                id: "http-auth",
                label: "HTTP Login",
                description: "A site behind Basic or Digest authentication asks to sign in: username, password, remember it, over a page on an insecure connection.",
            },
            GalleryStateSpec {
                id: "http-auth-retry",
                label: "HTTP Login · Wrong",
                description: "The server refused the login: asked again with the username kept and the error.",
            },
            GalleryStateSpec {
                id: "web-share",
                label: "Web Share",
                description: "A page shares a link with text (navigator.share): copy, email, the web chat sites, the QR code, Cancel.",
            },
            GalleryStateSpec {
                id: "web-share-qr",
                label: "Web Share · QR Code",
                description: "The shared link as a QR code to scan with a phone, with Done.",
            },
            GalleryStateSpec {
                id: "web-share-files",
                label: "Web Share · Files",
                description: "A page shares two files: they go only to the web chat sites.",
            },
            GalleryStateSpec {
                id: "tips",
                label: "Tooltip and Validation",
                description: "A title tooltip at the resting pointer, and a field's validation bubble.",
            },
        ],
    },
    GallerySectionSpec {
        id: "share",
        title: "Share",
        phase: 12,
        icon: "share",
        summary: "Share link confirmation modal dialog with optional display name and 'Don't ask me again' preference.",
        states: &[
            GalleryStateSpec {
                id: "confirm-named",
                label: "Confirm · Named",
                description: "Share link confirmation dialog with display name 'Alex' entered over the browser window.",
            },
            GalleryStateSpec {
                id: "confirm-empty",
                label: "Confirm · Anonymous",
                description: "Share link confirmation dialog with empty optional name field for anonymous sharing.",
            },
            GalleryStateSpec {
                id: "confirm-dont-ask",
                label: "Confirm · Don't Ask",
                description: "Share link confirmation dialog with 'Don't ask me again' checked.",
            },
            GalleryStateSpec {
                id: "receive-preview",
                label: "Receive · Preview",
                description: "Incoming share link preview overlay with folders, split view, stacked badge footer, and import button.",
            },
        ],
    },
    GallerySectionSpec {
        id: "settings",
        title: "Settings & Modules",
        phase: 13,
        icon: "settings",
        summary: "Native settings window (Zen and Zendia groups, search), extension toolbar buttons, and service-down states.",
        states: &[
            GalleryStateSpec {
                id: "passwords",
                label: "Passwords",
                description: "Passwords and Autofill: saving, filling, generating, breach alerts, exceptions, primary password, addresses, cards and form history.",
            },
            GalleryStateSpec {
                id: "look-and-feel",
                label: "Look & Feel",
                description: "Browser Layout preview cards, vertical tabs, Tokyonight theme & glass sliders, compact mode, and window drag.",
            },
            GalleryStateSpec {
                id: "tab-management",
                label: "Tabs",
                description: "Workspace tab cycling toggles, pinned tab restore/essentials, and Close Tab Shortcut Behavior.",
            },
            GalleryStateSpec {
                id: "spaces",
                label: "Spaces",
                description: "Session continuity, active spaces overview, and Create New Space link.",
            },
            GalleryStateSpec {
                id: "glance",
                label: "Glance",
                description: "Enable Glance toggle and link-click trigger modifier selector.",
            },
            GalleryStateSpec {
                id: "vim",
                label: "Vim",
                description: "Opt-in Vim mode toggle, mascot picker, mode indicator resting style, and quick shortcut reference.",
            },
            GalleryStateSpec {
                id: "agents",
                label: "Agents",
                description: "Default agent selector, side panel dock layout/side, automation toggles, and instructions link.",
            },
            GalleryStateSpec {
                id: "webchat",
                label: "Web Chat",
                description: "Web chat dock layout/side, configured sites list, and add custom chat site form.",
            },
            GalleryStateSpec {
                id: "shortcuts",
                label: "Shortcuts",
                description: "Keyboard Shortcuts editor: every standard shortcut by category with Edit, Clear and Restore.",
            },
            GalleryStateSpec {
                id: "search",
                label: "Search",
                description: "Default search engine picker and Firefox's search suggestion options.",
            },
            GalleryStateSpec {
                id: "privacy",
                label: "Privacy",
                description: "Privacy & Security: cookies and site data, history, HTTPS-Only, DNS over HTTPS, permissions, certificates.",
            },
            GalleryStateSpec {
                id: "extensions-services",
                label: "Ext & Services",
                description: "WebExtension cards with toolbar pin toggles and live Background Services state controls.",
            },
            GalleryStateSpec {
                id: "downloads-connection",
                label: "DL Connection",
                description: "Downloads settings: connections, retries, stall timeout, resuming, FTP mode, learned host limits.",
            },
            GalleryStateSpec {
                id: "downloads-proxy-dns",
                label: "DL Proxy & DNS",
                description: "Manual SOCKS5 proxy with login and test result; Quad9 over TLS with a DNS test result.",
            },
            GalleryStateSpec {
                id: "downloads-adapter",
                label: "DL Adapter",
                description: "Network adapters with their addresses, the WireGuard adapter chosen, and the kill switch on.",
            },
            GalleryStateSpec {
                id: "downloads-adapter-down",
                label: "DL Adapter Down",
                description: "The bound VPN adapter went away: the kill switch paused downloads and says why.",
            },
            GalleryStateSpec {
                id: "downloads-site-rules",
                label: "DL Site Rules",
                description: "Site rules with their badges, one switched off.",
            },
            GalleryStateSpec {
                id: "downloads-site-logins",
                label: "DL Site Logins",
                description: "Site logins for a web site and an FTP server, and where the passwords are kept.",
            },
            GalleryStateSpec {
                id: "downloads-capture",
                label: "DL Capture",
                description: "Which page downloads Zendia takes: types, sites, minimum size, and the click keys.",
            },
            GalleryStateSpec {
                id: "downloads-general",
                label: "DL General",
                description: "Duplicates, the clipboard, origin marks, notifications, the taskbar and the speed limit.",
            },
            GalleryStateSpec {
                id: "downloads-categories",
                label: "DL Categories",
                description: "Categories by file type with their folders.",
            },
            GalleryStateSpec {
                id: "downloads-finished",
                label: "DL Finished",
                description: "What happens when a download finishes, and a program to run.",
            },
            GalleryStateSpec {
                id: "downloads-archives",
                label: "DL Archives",
                description: "Testing, repairing and extracting archives, 7-Zip, limits and saved passwords.",
            },
            GalleryStateSpec {
                id: "downloads-video",
                label: "DL Video",
                description: "The defaults of every video download, by yt-dlp's option groups.",
            },
            GalleryStateSpec {
                id: "downloads-accounts",
                label: "DL Accounts",
                description: "Debrid accounts in order: premium, hosts, a refused sign-in; torrents through the account.",
            },
            GalleryStateSpec {
                id: "downloads-accounts-code",
                label: "DL Sign-in code",
                description: "Adding a Real-Debrid account: the code to type on its page, waiting for it.",
            },
            GalleryStateSpec {
                id: "downloads-automation",
                label: "DL Automation",
                description: "Agents managing downloads, the aria2 RPC running with its address and secret, the command line.",
            },
            GalleryStateSpec {
                id: "downloads-helpers",
                label: "DL Helpers",
                description: "yt-dlp with an update, ffmpeg installing, a system runtime, gallery-dl missing, own copies.",
            },
            GalleryStateSpec {
                id: "downloads-torrents",
                label: "DL Torrents",
                description: "Torrent session settings: port, discovery, speed, seeding limits, tracker policy and blocklist.",
            },
            GalleryStateSpec {
                id: "downloads-feeds",
                label: "DL Feeds",
                description: "RSS feeds (one failing), the items of one, rules, and what the rules took.",
            },
            GalleryStateSpec {
                id: "search-results",
                label: "Search",
                description: "Live settings search matching \"sidebar\" with grouped interactive controls.",
            },
            GalleryStateSpec {
                id: "search-empty",
                label: "No Matches",
                description: "Settings search empty state when no setting matches the typed query.",
            },
            GalleryStateSpec {
                id: "ext-toolbar-normal",
                label: "Ext Normal",
                description: "Contributed uBlock Origin extension button active in the top toolbar and Site Data Panel.",
            },
            GalleryStateSpec {
                id: "ext-toolbar-paused",
                label: "Ext Paused",
                description: "ExtensionServer stopped: paused extension toolbar button (II warning badge) and paused Site Data Panel.",
            },
            GalleryStateSpec {
                id: "service-down-agent",
                label: "Agent Down",
                description: "Agent panel with AgentServer stopped, preserving the conversation trace with Restart action.",
            },
            GalleryStateSpec {
                id: "service-down-input",
                label: "Input Down",
                description: "Vim Mode settings with InputServer stopped, noting fallback to standard shortcuts.",
            },
        ],
    },
    GallerySectionSpec {
        id: "notifications-permissions",
        title: "Notifications & Permissions",
        phase: 14,
        icon: "notifications",
        summary: "Anchored permission prompts (notifications, geolocation, camera/mic, screen share), fallback Liquid Glass notification toasts, sidebar sharing card, in-use indicators, and Settings → Privacy & Permissions.",
        states: &[
            GalleryStateSpec {
                id: "notif-prompt-open",
                label: "Notif Prompt",
                description: "Notification permission prompt anchored to the address bar with Always Block and Allow.",
            },
            GalleryStateSpec {
                id: "notif-prompt-waiting",
                label: "Notif Waiting",
                description: "Quiet waiting notification icon in the address bar when a site requests notifications without user interaction.",
            },
            GalleryStateSpec {
                id: "geo-prompt",
                label: "Geo Prompt",
                description: "Geolocation prompt with Remember this decision checkbox.",
            },
            GalleryStateSpec {
                id: "geo-prompt-private",
                label: "Geo Private",
                description: "Geolocation prompt in a private tab: Remember checkbox hidden and private notice shown.",
            },
            GalleryStateSpec {
                id: "mic-camera-prompt",
                label: "Cam & Mic",
                description: "Camera and microphone prompt with device pickers and Remember this decision checkbox.",
            },
            GalleryStateSpec {
                id: "screen-share-prompt",
                label: "Screen Share",
                description: "Screen sharing prompt with source picker, trust warning, and no Remember checkbox.",
            },
            GalleryStateSpec {
                id: "protocol-handler-prompt",
                label: "Protocol Handler",
                description: "A webmail asks to open email links (navigator.registerProtocolHandler): Add Application or Not Now.",
            },
            GalleryStateSpec {
                id: "storage-access-prompt",
                label: "Storage Access",
                description: "A site embedded in another asks for its own cookies there (document.requestStorageAccess).",
            },
            GalleryStateSpec {
                id: "system-denied",
                label: "System Denied",
                description: "OS-level permission denied notice with single OK action.",
            },
            GalleryStateSpec {
                id: "passkey-accounts",
                label: "Passkey Sign-in",
                description: "Passkey prompt grown out of the address bar's passkey button: the site's passkeys, a security key set apart below.",
            },
            GalleryStateSpec {
                id: "passkey-create",
                label: "Passkey Create",
                description: "Create a passkey: where to keep it (this device, or a security key or phone).",
            },
            GalleryStateSpec {
                id: "passkey-none",
                label: "No Passkey",
                description: "The site has no passkey here: how to sign in another way, OK only.",
            },
            GalleryStateSpec {
                id: "passkey-security-key",
                label: "Security Key",
                description: "Touch your security key: rings spread out from the key while the browser waits.",
            },
            GalleryStateSpec {
                id: "passkey-qr",
                label: "Phone QR",
                description: "Scan the QR code with a phone, or touch a security key.",
            },
            GalleryStateSpec {
                id: "passkey-new-pin",
                label: "New PIN",
                description: "Choose a PIN for the passkeys Zendia keeps: typed twice, Continue once they match.",
            },
            GalleryStateSpec {
                id: "passkey-wrong-pin",
                label: "Wrong PIN",
                description: "PIN of your passkeys after a wrong one, with the error under the field.",
            },
            GalleryStateSpec {
                id: "passkey-message",
                label: "Passkey Message",
                description: "The ceremony cannot go on: the security key has no passkey for the site.",
            },
            GalleryStateSpec {
                id: "passkey-waiting",
                label: "Passkey Waiting",
                description: "An option was picked: the step dims and takes no input until the engine's next step.",
            },
            GalleryStateSpec {
                id: "passkey-folded",
                label: "Passkey Folded",
                description: "A press outside folded the prompt into the address bar's passkey button.",
            },
            GalleryStateSpec {
                id: "notif-toasts",
                label: "Notif Toasts",
                description: "Zendia fallback Liquid Glass notification toasts: standard notification with site icon and sticky requireInteraction card.",
            },
            GalleryStateSpec {
                id: "sharing-card-active",
                label: "Sharing Active",
                description: "Sidebar sharing card with live camera and mic, address bar steady in-use pill, and tab row in-use badges.",
            },
            GalleryStateSpec {
                id: "sharing-card-muted",
                label: "Sharing Muted",
                description: "Sidebar sharing card with muted mic and camera off alongside the anchored address bar sharing popover.",
            },
            GalleryStateSpec {
                id: "settings-permissions",
                label: "Settings",
                description: "Settings → Privacy & Permissions with Do Not Disturb held banner, global default policies, and per-site lists.",
            },
        ],
    },
    GallerySectionSpec {
        id: "devtools",
        title: "Developer Tools",
        phase: 14,
        icon: "developer-tools",
        summary: "DevTools banner, tab performance monitor, Task Manager, Compositor Layers, Crash Overlays & Reports, WebCompat, Shortcuts, Content Blocking, and Search Suggestions.",
        states: &[
            GalleryStateSpec {
                id: "banner",
                label: "Banner",
                description: "Liquid Glass DevTools banner on port 6000 (solo and stacked with Performance Monitor).",
            },
            GalleryStateSpec {
                id: "dock-inspector",
                label: "Dock · Inspector",
                description: "Native docked DevTools pane showing live DOM tree, applied CSS rules, computed styles, and box model.",
            },
            GalleryStateSpec {
                id: "dock-console",
                label: "Dock · Console",
                description: "Native docked DevTools Console panel with log/warn/error entries, object expansion, stack traces, and JS REPL.",
            },
            GalleryStateSpec {
                id: "dock-debugger",
                label: "Dock · Debugger",
                description: "Native docked DevTools Debugger panel with sources, breakpoints, pause/step controls, call stack, and scopes.",
            },
            GalleryStateSpec {
                id: "dock-network",
                label: "Dock · Network",
                description: "Native docked DevTools Network panel with category filters, waterfall bars, and Headers/Request/Response/Timings.",
            },
            GalleryStateSpec {
                id: "dock-style-editor",
                label: "Dock · Styles",
                description: "Native docked DevTools Style Editor panel listing page stylesheets with line-numbered CSS viewer.",
            },
            GalleryStateSpec {
                id: "dock-storage",
                label: "Dock · Storage",
                description: "Native docked DevTools Storage panel showing Cookies, Local Storage, Session Storage, and IndexedDB.",
            },
            GalleryStateSpec {
                id: "dock-accessibility",
                label: "Dock · A11y",
                description: "Native docked DevTools Accessibility panel with live accessibility tree, properties, and DOM jump.",
            },
            GalleryStateSpec {
                id: "perf-monitor",
                label: "Perf Monitor",
                description: "Per-tab performance monitor bar with CPU sparkline, memory, network rates, and FPS.",
            },
            GalleryStateSpec {
                id: "task-manager",
                label: "Task Manager",
                description: "Process Manager table with site groups, expanded ladybird.org site, and Spare section.",
            },
            GalleryStateSpec {
                id: "task-manager-filtered",
                label: "TM Filtered",
                description: "Task Manager filtered by query \"freya\" auto-expanding the matching site group.",
            },
            GalleryStateSpec {
                id: "compositor-layers",
                label: "Layers",
                description: "Compositor Layers inspector with visibility toggles, RGB outline swatches, and raster legend.",
            },
            GalleryStateSpec {
                id: "developer-menu",
                label: "Dev Menu",
                description: "Application menu opened to the Developer subview with live toggles and nested submenus.",
            },
            GalleryStateSpec {
                id: "crash-normal",
                label: "Crash Normal",
                description: "Full-surface Liquid Glass crash overlay for a crashed WebContent process.",
            },
            GalleryStateSpec {
                id: "crash-oom",
                label: "Crash OOM",
                description: "Full-surface Liquid Glass crash overlay when a tab exceeds its memory limit.",
            },
            GalleryStateSpec {
                id: "crash-review",
                label: "Crash Review",
                description: "Crash overlay with embedded CrashReportReview form, URL checkbox, and full report viewer.",
            },
            GalleryStateSpec {
                id: "crash-sent",
                label: "Crash Sent",
                description: "Crash report review once its GitHub issue is open, with a primary Reload page button.",
            },
            GalleryStateSpec {
                id: "crash-reports-modal",
                label: "Crash Modal",
                description: "Pending Crash Reports modal listing saved crash diagnostics on disk.",
            },
            GalleryStateSpec {
                id: "webcompat-review",
                label: "Report Issue",
                description: "Report Website Issue modal with editable URL, description, and diagnostics disclosure.",
            },
            GalleryStateSpec {
                id: "shortcuts",
                label: "Shortcuts",
                description: "Categorized Standard Mode keyboard shortcuts modal opened from Help menu.",
            },
            GalleryStateSpec {
                id: "site-panel-blocking",
                label: "Blocking",
                description: "Site Data Panel showing live Hub content blocking (3 blocked vs site-disabled shield).",
            },
            GalleryStateSpec {
                id: "urlbar-suggestions",
                label: "Suggestions",
                description: "Floating address bar displaying merged OpenSearch remote suggestions.",
            },
        ],
    },
    GallerySectionSpec {
        id: "fullscreen-gestures",
        title: "Fullscreen & Gestures",
        phase: 15,
        icon: "fullscreen",
        summary: "Browser fullscreen (F11) edge-reveal chrome, DOM fullscreen and keyboard/pointer lock notices, fullscreen app menu, and touchpad swipe indicators.",
        states: &[
            GalleryStateSpec {
                id: "f11-hidden",
                label: "F11 Hidden",
                description: "Browser fullscreen (F11) with sidebar and top toolbar hidden edge-to-edge.",
            },
            GalleryStateSpec {
                id: "f11-revealed",
                label: "F11 Revealed",
                description: "Browser fullscreen (F11) with floating Liquid Glass sidebar revealed at the edge.",
            },
            GalleryStateSpec {
                id: "app-menu-fullscreen",
                label: "Menu (Fullscreen)",
                description: "App menu in fullscreen showing Exit Full Screen (F11) and updated zoom-row icon.",
            },
            GalleryStateSpec {
                id: "dom-fullscreen-notice",
                label: "DOM Notice",
                description: "Page fullscreen edge-to-edge with Liquid Glass domain notice and Exit Full Screen (Esc) button.",
            },
            GalleryStateSpec {
                id: "dom-fullscreen-no-domain",
                label: "DOM Local Doc",
                description: "Page fullscreen notice for a local/non-host document ('This document is now full screen').",
            },
            GalleryStateSpec {
                id: "dom-fullscreen-keyboard-lock",
                label: "Keyboard Lock",
                description: "Page fullscreen notice with Keyboard Lock active (4 s timeout, 'Press and hold Esc').",
            },
            GalleryStateSpec {
                id: "pointer-lock-notice",
                label: "Pointer Lock",
                description: "Pointer lock Liquid Glass notice (0 ms delay, 3 s timeout, Esc to release).",
            },
            GalleryStateSpec {
                id: "swipe-back-pulling",
                label: "Swipe Back (Pull)",
                description: "Touchpad swipe back below the 25% commit threshold on the left page edge.",
            },
            GalleryStateSpec {
                id: "swipe-back-ready",
                label: "Swipe Back (Ready)",
                description: "Touchpad swipe back past threshold with accent-tinted Liquid Glass circle.",
            },
            GalleryStateSpec {
                id: "swipe-forward-ready",
                label: "Swipe Fwd (Ready)",
                description: "Touchpad swipe forward past threshold on the right page edge.",
            },
        ],
    },
    GallerySectionSpec {
        id: "media-pip",
        title: "Media & PiP",
        phase: 10,
        icon: "picture-in-picture",
        summary: "Sidebar media controls (notes, marquee, 3-card stack, livestream, Reduce Motion), floating Picture-in-Picture player controls & popovers, and right-edge video hover toggle.",
        states: &[
            GalleryStateSpec {
                id: "sidebar-playing",
                label: "Sidebar Playing",
                description: "Collapsed media card with rising musical notes and address bar Picture-in-Picture button.",
            },
            GalleryStateSpec {
                id: "sidebar-expanded",
                label: "Sidebar Expanded",
                description: "Hovered expanded card with 10 s scrolling long title/artist, seek scrubber, PiP, and dismiss.",
            },
            GalleryStateSpec {
                id: "sidebar-stacked",
                label: "3 Stacked Cards",
                description: "Three stacked background media sessions with graduated Liquid Glass presence.",
            },
            GalleryStateSpec {
                id: "sidebar-livestream",
                label: "Livestream Card",
                description: "Expanded card for a live stream with time labels and seek bar hidden.",
            },
            GalleryStateSpec {
                id: "sidebar-reduced-motion",
                label: "Reduced Motion",
                description: "Sidebar media card with Reduce Motion enabled: static notes badge and static ellipsis.",
            },
            GalleryStateSpec {
                id: "pip-player",
                label: "PiP Controls",
                description: "Floating Picture-in-Picture player with Clear Liquid Glass hover controls.",
            },
            GalleryStateSpec {
                id: "pip-player-clean",
                label: "PiP Clean",
                description: "Picture-in-Picture window unhovered with all controls hidden.",
            },
            GalleryStateSpec {
                id: "pip-player-popovers",
                label: "Speed & Subtitles",
                description: "PiP playback speed presets and subtitles on/off + font size glass popovers.",
            },
            GalleryStateSpec {
                id: "pip-player-livestream",
                label: "PiP Livestream",
                description: "PiP player on a live stream hiding the scrubber and ±5 s seek buttons.",
            },
            GalleryStateSpec {
                id: "pip-hover-toggle",
                label: "Hover PiP Toggle",
                description: "Right-edge Liquid Glass PiP toggle over a video >= 45 s plus address bar PiP trigger.",
            },
            GalleryStateSpec {
                id: "drm-bars",
                label: "DRM Notification Bars",
                description: "Tab-level Liquid Glass bars for Widevine CDM installing, Enable DRM prompt, and CDM crash recovery.",
            },
            GalleryStateSpec {
                id: "widevine-module",
                label: "Widevine CDM",
                description: "Settings → Extensions card for Widevine Content Decryption Module provided by Google Inc.",
            },
        ],
    },
    GallerySectionSpec {
        id: "import-default-spell",
        title: "Import, Default & Spell",
        phase: 15,
        icon: "import",
        summary: "Browser data import dialog (Chrome/Firefox/Zen/Arc/files), Default Browser prompt, Settings → General, and Hunspell spelling context menu.",
        states: &[
            GalleryStateSpec {
                id: "import-select",
                label: "Import: Source & Profiles",
                description: "Glass dialog selecting Chrome with Personal, Work, and All profiles plus resource toggles and pinned-folder option.",
            },
            GalleryStateSpec {
                id: "import-zen-spaces",
                label: "Import: Zen Spaces",
                description: "Glass dialog with Zen selected showing Spaces and pinned tabs alongside bookmarks, history, and passwords.",
            },
            GalleryStateSpec {
                id: "import-progress",
                label: "Import: In Progress",
                description: "Glass dialog displaying active profile import progress.",
            },
            GalleryStateSpec {
                id: "import-done",
                label: "Import: Complete",
                description: "Glass dialog showing exact imported counts across bookmarks, pinned folders, history, passwords, spaces, essentials, and a keyring warning.",
            },
            GalleryStateSpec {
                id: "import-empty",
                label: "Import: No Browsers",
                description: "Empty discovery state offering rescan plus Bookmarks HTML/JSON and Passwords CSV file imports.",
            },
            GalleryStateSpec {
                id: "default-prompt",
                label: "Default Browser Prompt",
                description: "Liquid Glass 'Make Zendia your default browser?' startup prompt with Don't ask again checkbox.",
            },
            GalleryStateSpec {
                id: "settings-general",
                label: "Settings → General",
                description: "Native Settings General group: Default browser, Import browser data, and Hunspell spell checking + dictionaries + personal words.",
            },
            GalleryStateSpec {
                id: "spell-context-menu",
                label: "Spelling Context Menu",
                description: "Editable field context menu with spelling guesses, Ignore Spelling, Add to Dictionary, Check Spelling, and Languages submenu.",
            },
        ],
    },
    GallerySectionSpec {
        id: "windows-private",
        title: "Windows & Private",
        phase: 15,
        icon: "private-window",
        summary: "Private Window Liquid Glass chrome, Close Tabs / Quit Shortcut warning modals, Recently Closed Windows submenu, and Link window actions.",
        states: &[
            GalleryStateSpec {
                id: "private-window",
                label: "Private Window",
                description: "Private Window shell in cool obsidian-slate / frosted silver-slate Liquid Glass with Private indicator badge and calm empty surface.",
            },
            GalleryStateSpec {
                id: "close-tabs-dialog",
                label: "Close Warnings",
                description: "Close N tabs? and Close N windows? confirmation cards on frosted Liquid Glass.",
            },
            GalleryStateSpec {
                id: "quit-shortcut-dialog",
                label: "Quit Shortcut",
                description: "Ctrl+Q 3-button Quit Zendia or close current tab? and single-window confirmation cards.",
            },
            GalleryStateSpec {
                id: "startup-notice",
                label: "Startup Notices",
                description: "Zendia is running but stuck, could not start, or stopped on an error.",
            },
            GalleryStateSpec {
                id: "closed-windows-menu",
                label: "Closed Windows",
                description: "History -> Recently Closed Windows submenu and Link context menu window actions.",
            },
        ],
    },
    GallerySectionSpec {
        id: "dnd",
        title: "Drag & Drop",
        phase: 15,
        icon: "folder",
        summary: "Cross-boundary drag and drop: incoming files/links/text onto tab list, tabs, spaces, split edges, address bar, and web pages, plus outgoing file and link drags.",
        states: &[
            GalleryStateSpec {
                id: "drop-tab-list",
                label: "Drop: Tab List",
                description: "External link hovering between sidebar tabs with accent insertion bar and Liquid Glass preview pill.",
            },
            GalleryStateSpec {
                id: "drop-tab-load",
                label: "Drop: Load in Tab",
                description: "External link hovering middle 50% of a tab row showing load-in-tab highlight.",
            },
            GalleryStateSpec {
                id: "drop-space-icon",
                label: "Drop: Space Icon",
                description: "External link hovering an inactive Space icon showing accent highlight and 500 ms dwell hint.",
            },
            GalleryStateSpec {
                id: "drop-split-edge",
                label: "Drop: Split Edge",
                description: "External link hovering the right split edge showing the animated SplitDropZoneOverlay.",
            },
            GalleryStateSpec {
                id: "drop-address-bar",
                label: "Drop: Address Bar",
                description: "External text hovering the Address Bar with accent border ring and Navigate or search hint.",
            },
            GalleryStateSpec {
                id: "drop-page-hover",
                label: "Drop: Page Hover",
                description: "External file hovering the web page showing accent frame and floating Liquid Glass drop badge.",
            },
            GalleryStateSpec {
                id: "drag-download-out",
                label: "Drag Out: Download",
                description: "Finished download dragged from Downloads library toward an external OS app.",
            },
            GalleryStateSpec {
                id: "drag-history-link",
                label: "Drag Out: History Link",
                description: "History row dragged from Library toward an external OS app as text/x-moz-url + text/uri-list.",
            },
        ],
    },
    GallerySectionSpec {
        id: "profiles",
        title: "Profiles",
        phase: 16,
        icon: "account",
        summary: "The Profiles panel, naming a new profile, changing one, the window that asks at startup, a new profile's first tab, and the marks.",
        states: &[
            GalleryStateSpec {
                id: "profiles-panel",
                label: "Panel",
                description: "Four profiles with the default, the one of this window, the way to a new one, and Ask at startup.",
            },
            GalleryStateSpec {
                id: "profiles-one",
                label: "Only One",
                description: "The panel with a single profile.",
            },
            GalleryStateSpec {
                id: "profiles-naming",
                label: "New Profile",
                description: "The naming card on its own, in the list and narrow.",
            },
            GalleryStateSpec {
                id: "profiles-edit",
                label: "Change",
                description: "Another profile's card, and that of this window's own profile.",
            },
            GalleryStateSpec {
                id: "profiles-startup",
                label: "Ask at Startup",
                description: "The window before the first window, with and without a link.",
            },
            GalleryStateSpec {
                id: "profiles-first-tab",
                label: "First Tab",
                description: "A new profile's empty tab with what it can copy.",
            },
            GalleryStateSpec {
                id: "profiles-first-tab-narrow",
                label: "First Tab, Narrow",
                description: "The first tab with little room.",
            },
            GalleryStateSpec {
                id: "home-tab",
                label: "Empty Tab",
                description: "The avatar, the greeting and the search field of an empty tab.",
            },
            GalleryStateSpec {
                id: "home-tab-small",
                label: "Empty Tab, Small",
                description: "The empty tab with little room.",
            },
            GalleryStateSpec {
                id: "profiles-marks",
                label: "Marks",
                description: "Every symbol on every colour, and the sizes a mark has.",
            },
        ],
    },
    GallerySectionSpec {
        id: "profiles-updates",
        title: "Updates",
        phase: 16,
        icon: "update",
        summary: "Floating Update Prompts, About Zendia update states, Settings → General, and post-update sidebar notification.",
        states: &[
            GalleryStateSpec {
                id: "update-prompts",
                label: "Update Prompts",
                description: "Floating Liquid Glass prompts for Available, Ready for Restart, and Manual Download.",
            },
            GalleryStateSpec {
                id: "about-update-states",
                label: "About Updater",
                description: "About Zendia cards in Available, Downloading, and Ready for Restart states.",
            },
            GalleryStateSpec {
                id: "settings-general",
                label: "Settings → General",
                description: "Settings → General with Profiles and Zendia Updates sections.",
            },
            GalleryStateSpec {
                id: "post-update-banner",
                label: "Post-Update & Menu",
                description: "Sidebar Update Complete! notification and App Menu update banner.",
            },
        ],
    },
    GallerySectionSpec {
        id: "reader-view",
        title: "Reader View",
        phase: 16,
        icon: "reader-mode",
        summary: "Native Reader View with Mozilla Readability extraction, Liquid Glass floating toolbar, typography & advanced spacing, Default/Custom colour schemes, Read Aloud (Narrate), RTL layout, and About Licenses.",
        states: &[
            GalleryStateSpec {
                id: "default",
                label: "Default (Auto)",
                description: "Article rendered in Auto theme matching Zendia's scheme with embedded illustration and floating toolbar.",
            },
            GalleryStateSpec {
                id: "theme-light",
                label: "Theme: Light",
                description: "Light colour scheme with the Theme popover open on the Default presets tab.",
            },
            GalleryStateSpec {
                id: "theme-dark",
                label: "Theme: Dark",
                description: "Dark colour scheme with dimmed images and high-contrast cyan links.",
            },
            GalleryStateSpec {
                id: "theme-sepia",
                label: "Theme: Sepia",
                description: "Warm sepia paper background and brown ink palette.",
            },
            GalleryStateSpec {
                id: "theme-contrast",
                label: "Theme: Contrast",
                description: "High-contrast black/white palette with vivid yellow focus and accents.",
            },
            GalleryStateSpec {
                id: "theme-gray",
                label: "Theme: Gray",
                description: "Low-glare neutral gray reading palette.",
            },
            GalleryStateSpec {
                id: "theme-custom",
                label: "Theme: Custom",
                description: "User-defined custom colours with the Theme popover open on the Custom tab.",
            },
            GalleryStateSpec {
                id: "typography-popover",
                label: "Text & Layout",
                description: "Text and layout popover open with font family, weight, width/line sliders, and Advanced controls expanded.",
            },
            GalleryStateSpec {
                id: "narrate-speaking",
                label: "Read Aloud",
                description: "Listen (Narrate) popover open with transport controls, speed slider, voice picker, and spoken paragraph highlighted.",
            },
            GalleryStateSpec {
                id: "rtl-article",
                label: "RTL (Arabic)",
                description: "Right-to-left Arabic article with right-aligned typography and floating toolbar on the right edge.",
            },
            GalleryStateSpec {
                id: "loading-error",
                label: "States & Licenses",
                description: "Error and Loading states alongside About -> Licenses showing Mozilla Readability (Apache-2.0).",
            },
        ],
    },
    GallerySectionSpec {
        id: "translation",
        title: "Page Translation",
        phase: 17,
        icon: "translate",
        summary: "Firefox 160 full-page translation: address bar translate button & active language badge, Liquid Glass offer/revisit/settings/unsupported/error/downloading panels, and Settings -> General -> Languages & Translations.",
        states: &[
            GalleryStateSpec {
                id: "offer-intro",
                label: "First-Run Offer",
                description: "First-run intro panel with on-device privacy copy and offered translate icon in the address bar.",
            },
            GalleryStateSpec {
                id: "offer-default",
                label: "Default Offer",
                description: "Standard Translate from / Translate to panel after the user has translated before.",
            },
            GalleryStateSpec {
                id: "revisit-translated",
                label: "Translated Revisit",
                description: "Active address bar translate pill with EN badge and Show original revisit card.",
            },
            GalleryStateSpec {
                id: "settings-menu",
                label: "Settings Menu",
                description: "Gear menu with Always/Never translate language & site, Always offer, Higher-quality models, and Manage languages.",
            },
            GalleryStateSpec {
                id: "unsupported",
                label: "Unsupported",
                description: "Unsupported detected language state offering Change source language.",
            },
            GalleryStateSpec {
                id: "error-loading",
                label: "Downloading & Error",
                description: "Offline language pack downloading spinner and retryable translation error banner.",
            },
            GalleryStateSpec {
                id: "settings-languages",
                label: "Settings · Languages",
                description: "Settings -> General -> Languages & Translations with preferred languages, automatic lists, and offline model downloads.",
            },
        ],
    },
    GallerySectionSpec {
        id: "sync",
        title: "Account & Sync",
        phase: 9,
        icon: "sync",
        summary: "Firefox Account toolbar button and popover, Settings → Sync, Library → Synced Tabs, Send Tab, and confirmation dialogs.",
        states: &[
            GalleryStateSpec {
                id: "popover-states",
                label: "Account Popover",
                description: "Account avatar badges plus Signed Out, Signed In (with Send Tab devices), and Syncing popovers.",
            },
            GalleryStateSpec {
                id: "popover-problems",
                label: "Popover Errors",
                description: "Account popover states for unverified email, expired session reauth, and paused SyncServer.",
            },
            GalleryStateSpec {
                id: "settings-signed-out",
                label: "Settings (Out)",
                description: "Settings → Sync when signed out with Mozilla account sign-in CTA and keyring notice.",
            },
            GalleryStateSpec {
                id: "settings-signed-in",
                label: "Settings (In)",
                description: "Settings → Sync when signed in with device name, Choose what to sync (including Zen Spaces), and connected devices.",
            },
            GalleryStateSpec {
                id: "settings-problems",
                label: "Settings (Errors)",
                description: "Settings → Sync showing expired session reconnect banner and paused SyncServer status.",
            },
            GalleryStateSpec {
                id: "synced-tabs",
                label: "Synced Tabs",
                description: "Library → Synced Tabs populated with mobile and desktop devices, Open All, and remote Close Tab.",
            },
            GalleryStateSpec {
                id: "synced-tabs-signed-out",
                label: "Synced Tabs (Out)",
                description: "Library → Synced Tabs signed-out empty state.",
            },
            GalleryStateSpec {
                id: "dialogs-account",
                label: "Sign Out & Disconnect",
                description: "Sign Out (with optional local data wipe) and Disconnect Sync confirmation dialogs.",
            },
            GalleryStateSpec {
                id: "dialogs-confirm",
                label: "Merge & Space Delete",
                description: "Different-account merge warning and Zen Spaces remote-delete confirmation dialogs.",
            },
        ],
    },
];

/// Looks up a registered gallery section by its stable `id`.
pub fn find_section(id: &str) -> Option<&'static GallerySectionSpec> {
    GALLERY_SECTIONS.iter().find(|section| section.id == id)
}

/// Looks up a named state within `section` by `state_id`.
pub fn find_state(section: &GallerySectionSpec, state_id: &str) -> Option<&'static GalleryStateSpec> {
    section.states.iter().find(|state| state.id == state_id)
}

/// Returns the first (default) state id of `section`.
pub fn default_state_id(section: &GallerySectionSpec) -> &'static str {
    section.states.first().map(|state| state.id).unwrap_or("all")
}

/// Startup configuration parsed from `zendia-gallery` CLI flags.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GalleryLaunchOptions {
    pub initial_section: String,
    pub initial_state: Option<String>,
    pub initial_theme: ThemeScheme,
    pub window_width: u32,
    pub window_height: u32,
}

impl Default for GalleryLaunchOptions {
    fn default() -> Self {
        Self {
            initial_section: GALLERY_SECTIONS[0].id.to_string(),
            initial_state: None,
            initial_theme: ThemeScheme::Dark,
            window_width: 1440,
            window_height: 920,
        }
    }
}

impl GalleryLaunchOptions {
    /// Parses CLI flags (`--section <id>`, `--state <id>`, `--theme light|dark|system`, `--size WxH`).
    /// Unknown or invalid values fall back to safe defaults so the gallery always starts.
    pub fn parse_args<I>(args: I) -> Self
    where
        I: IntoIterator<Item = String>,
    {
        let mut options = Self::default();
        let mut iter = args.into_iter();
        while let Some(arg) = iter.next() {
            if let Some(value) = arg.strip_prefix("--section=") {
                options.apply_section(value);
            } else if arg == "--section"
                && let Some(value) = iter.next()
            {
                options.apply_section(&value);
            } else if let Some(value) = arg.strip_prefix("--state=") {
                options.initial_state = Some(value.to_string());
            } else if arg == "--state"
                && let Some(value) = iter.next()
            {
                options.initial_state = Some(value);
            } else if let Some(value) = arg.strip_prefix("--theme=") {
                options.apply_theme(value);
            } else if arg == "--theme"
                && let Some(value) = iter.next()
            {
                options.apply_theme(&value);
            } else if let Some(value) = arg.strip_prefix("--size=") {
                options.apply_size(value);
            } else if arg == "--size"
                && let Some(value) = iter.next()
            {
                options.apply_size(&value);
            }
        }
        options
    }

    fn apply_section(&mut self, value: &str) {
        if let Some(section) = find_section(value) {
            self.initial_section = section.id.to_string();
        }
    }

    fn apply_theme(&mut self, value: &str) {
        match value.to_ascii_lowercase().as_str() {
            "light" => self.initial_theme = ThemeScheme::Light,
            "dark" => self.initial_theme = ThemeScheme::Dark,
            "system" => self.initial_theme = ThemeScheme::System,
            _ => {}
        }
    }

    fn apply_size(&mut self, value: &str) {
        if let Some((w, h)) = value.split_once('x')
            && let (Ok(width), Ok(height)) = (w.parse::<u32>(), h.parse::<u32>())
            && width >= 640
            && height >= 480
        {
            self.window_width = width;
            self.window_height = height;
        }
    }

    /// Resolves the initial state id against the selected section, falling back to the section's default state.
    pub fn resolved_initial_state(&self) -> &'static str {
        let section = find_section(&self.initial_section).unwrap_or(&GALLERY_SECTIONS[0]);
        self.initial_state
            .as_deref()
            .and_then(|state_id| find_state(section, state_id))
            .map(|state| state.id)
            .unwrap_or_else(|| default_state_id(section))
    }

    pub fn help_text() -> String {
        let section_ids: Vec<&str> = GALLERY_SECTIONS.iter().map(|s| s.id).collect();
        format!(
            "Usage: zendia-gallery [OPTIONS]\n\n\
             Options:\n\
               --section <id>            Initial section ({})\n\
               --state <id>              Initial named state within the section\n\
               --theme <light|dark|sys>  Initial color scheme (default: dark)\n\
               --size <WxH>              Window dimensions in pixels (default: 1440x920)\n\
               -h, --help                Show this message\n",
            section_ids.join(", ")
        )
    }
}

/// Result recorded when a gallery control invokes a command through [`GalleryCore`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CommandLogOutcome {
    Handled,
    Unhandled,
    Error(String),
}

/// One command invocation recorded by [`GalleryCore`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandLogEntry {
    pub sequence: u64,
    pub command: String,
    pub detail: String,
    pub outcome: CommandLogOutcome,
}

const MAX_COMMAND_LOG: usize = 32;

/// Thin [`BrowserCore`] wrapper around [`StubBackend`] that forwards every call to the stub while keeping an in-memory
/// ring buffer of invoked commands (including unhandled ones) for display in the gallery's status strip.
pub struct GalleryCore {
    stub: Arc<StubBackend>,
    next_seq: AtomicU64,
    log: Mutex<VecDeque<CommandLogEntry>>,
    notifier: async_channel::Sender<CommandLogEntry>,
    updates: async_channel::Receiver<CommandLogEntry>,
    profile_root: PathBuf,
}

impl Drop for GalleryCore {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.profile_root);
    }
}

impl GalleryCore {
    pub fn new(initial_theme: ThemeScheme) -> Self {
        let stub = Arc::new(StubBackend::new());
        stub.replace_model(crate::gallery::sections::gallery_sample_model());
        // The profiles on show are never the user's own.
        static GALLERIES: AtomicU64 = AtomicU64::new(0);
        let profile_root = std::env::temp_dir().join(format!(
            "zendia-gallery-profiles-{}-{}",
            std::process::id(),
            GALLERIES.fetch_add(1, Ordering::Relaxed)
        ));
        stub.set_profile_registry_roots(profile_root.clone(), profile_root.clone());
        let _ = stub.invoke(Command::ThemeSet {
            scheme: Some(initial_theme),
            overrides: None,
        });
        let (notifier, updates) = async_channel::unbounded();
        Self {
            stub,
            next_seq: AtomicU64::new(1),
            log: Mutex::new(VecDeque::with_capacity(MAX_COMMAND_LOG)),
            notifier,
            updates,
            profile_root,
        }
    }

    /// Where the gallery's profiles are listed, and where they are.
    pub fn profile_roots(&self) -> (PathBuf, PathBuf) {
        (self.profile_root.clone(), self.profile_root.clone())
    }

    /// Underlying stub backend, used by gallery demo controls that emit sample InputServer events.
    pub fn stub(&self) -> &Arc<StubBackend> {
        &self.stub
    }

    /// Channel delivering each newly recorded command log entry to the gallery UI.
    pub fn log_updates(&self) -> async_channel::Receiver<CommandLogEntry> {
        self.updates.clone()
    }

    /// Snapshot of recent command invocations, newest last.
    pub fn recent_log(&self) -> Vec<CommandLogEntry> {
        self.log
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .iter()
            .cloned()
            .collect()
    }

    fn record(&self, command: &str, detail: String, outcome: CommandLogOutcome) {
        let entry = CommandLogEntry {
            sequence: self.next_seq.fetch_add(1, Ordering::Relaxed),
            command: command.to_string(),
            detail,
            outcome,
        };
        {
            let mut log = self.log.lock().unwrap_or_else(|error| error.into_inner());
            if log.len() >= MAX_COMMAND_LOG {
                log.pop_front();
            }
            log.push_back(entry.clone());
        }
        let _ = self.notifier.try_send(entry);
    }
}

fn format_command_detail(command: &Command) -> String {
    match command {
        Command::TabNew { url, .. } => url.clone().unwrap_or_else(|| "about:newtab".to_string()),
        Command::TabClose { tab_id, force } => format!("tab={tab_id:?} force={force}"),
        Command::TabActivate { tab_id } => format!("tab={}", tab_id.0),
        Command::NavigationLoadUrl { input, .. } => input.clone(),
        Command::AddressBarOpen {
            new_tab,
            initial_query,
            filter,
        } => {
            format!("new_tab={new_tab} query={initial_query:?} filter={filter:?}")
        }
        Command::AddressBarSubmit { input, new_tab } => format!("\"{input}\" new_tab={new_tab}"),
        Command::AddressBarSwitchToTab { tab_id } => format!("tab={}", tab_id.0),
        Command::PaletteOpen { initial_query } => format!("query={initial_query:?}"),
        Command::SitePermissionSet {
            origin,
            permission,
            state,
        } => format!("{}={} origin={origin:?}", permission.as_str(), state.as_str()),
        Command::SiteTrackingProtectionToggle { origin } | Command::SiteClearData { origin } => {
            format!("origin={origin:?}")
        }
        Command::SiteBookmarkToggle { tab_id }
        | Command::SiteScreenshot { tab_id }
        | Command::SiteShare { tab_id }
        | Command::SiteReaderModeToggle { tab_id } => format!("tab={tab_id:?}"),
        Command::SettingsSetSearchEngine { name, search_url } => format!("{name} ({search_url})"),
        Command::SpaceSwitch { space_id } => format!("space={}", space_id.0),
        Command::SpaceClearTabs { space_id } => format!("space={space_id:?}"),
        Command::TabPin { tab_id }
        | Command::TabUnpin { tab_id }
        | Command::TabTogglePin { tab_id }
        | Command::TabAddToEssentials { tab_id }
        | Command::TabRemoveFromEssentials { tab_id }
        | Command::TabToggleEssential { tab_id }
        | Command::TabToggleMute { tab_id }
        | Command::TabDuplicate { tab_id }
        | Command::TabStartRename { tab_id } => format!("tab={tab_id:?}"),
        Command::TabRename { tab_id, title } => format!("tab={tab_id:?} title=\"{title}\""),
        Command::TabMove { tab_id, target } => format!("tab={} -> {target:?}", tab_id.0),
        Command::TabMoveToFolder { tab_id, folder_id } => format!("tab={tab_id:?} folder={folder_id:?}"),
        Command::TabsMoveToFolder { tab_ids, folder_id } => format!("tabs={tab_ids:?} folder={folder_id:?}"),
        Command::TabMoveToSpace { tab_id, space_id } => format!("tab={tab_id:?} space={}", space_id.0),
        Command::FolderCreate { name, space_id, .. } => format!("name={name:?} space={space_id:?}"),
        Command::FolderGroupTabs { name, tab_ids, .. } => format!("name={name:?} tabs={tab_ids:?}"),
        Command::FolderRename { folder_id, name } => format!("folder={} name=\"{name}\"", folder_id.0),
        Command::FolderStartRename { folder_id }
        | Command::FolderDelete { folder_id }
        | Command::FolderUnpack { folder_id }
        | Command::FolderToggleCollapsed { folder_id } => format!("folder={}", folder_id.0),
        Command::NotificationDismiss { notification_id } => format!("notification={}", notification_id.0),
        Command::SplitAdd { tab_id, direction } => format!("tab={} {direction:?}", tab_id.0),
        Command::PanelToggle { panel_id } => panel_id.as_str().to_string(),
        Command::AgentSend { prompt, .. } => prompt.clone(),
        Command::AgentDismiss { conversation_id } => format!("conversation={}", conversation_id.0),
        Command::WebChatSelectSite { site_id } | Command::WebChatRemoveSite { site_id } => site_id.0.clone(),
        Command::WebChatAddSite { url, .. } => url.clone(),
        Command::WebChatSetDictating { listening } => format!("listening={listening}"),
        Command::WebChatAsk { site_id, prompt } => format!("{}: {prompt}", site_id.0),
        Command::ThemeSet { scheme, .. } => format!("scheme={scheme:?}"),
        Command::LayoutSetToolbarLayout { layout } => format!("layout={layout:?}"),
        Command::LayoutSetCompactMode { enabled } => format!("enabled={enabled}"),
        Command::SidebarSetExpanded { expanded } => format!("expanded={expanded}"),
        Command::SidebarSetSide { side } => format!("side={side:?}"),
        Command::SidebarSetWidth { width } => format!("width={width:.0}"),
        Command::VimSetEnabled { enabled } => format!("enabled={enabled}"),
        Command::ExplorerMove { direction, count } | Command::ToolbarFocusMove { direction, count } => {
            format!("direction={} count={}", direction.as_str(), count.unwrap_or(1))
        }
        Command::ExplorerSelect { range } => format!("range={range}"),
        Command::FocusHintInput { key } => format!("key={key:?}"),
        Command::WindowModeFocusPane { pane } => format!("pane={pane}"),
        Command::WindowModeMovePane { direction } => format!("direction={}", direction.as_str()),
        Command::PageCopyLink { url } => url.clone(),
        Command::PageOpenLinkInNewTab { url, activate, .. } => format!("{url} activate={activate}"),
        Command::PageReplaceMisspelling { replacement, .. } => replacement.clone(),
        Command::PageIgnoreMisspelling { word, .. } | Command::PageLearnMisspelling { word, .. } => word.clone(),
        Command::MediaContextAction { action, .. } => action.as_str().to_string(),
        Command::PageSelectDropdownChoose { item_id, .. } => format!("item_id={item_id:?}"),
        Command::PickerOpen { name, request_id } => format!("name={name:?} request_id={request_id:?}"),
        Command::PickerChoose { request_id, item_id } => format!("request_id={request_id:?} item={item_id}"),
        Command::PickerClose { request_id } => format!("request_id={request_id:?}"),
        Command::RegionPick { tab_id } => format!("tab={tab_id:?}"),
        Command::RegionCapture {
            tab_id,
            rect,
            whole_page,
        } => format!("tab={tab_id:?} whole_page={whole_page} rect={rect:?}"),
        Command::RegionCancel => "cancelled".to_string(),
        Command::OnboardingGoto { moment } => format!("moment={}", moment.as_str()),
        Command::ShieldSetEnabled { enabled } | Command::ImportSetDefaultBrowser { enabled } => {
            format!("enabled={enabled}")
        }
        Command::OnboardingSetAgent { agent_id } => format!("agent={agent_id}"),
        Command::OnboardingSetSites { urls } => urls.join(" "),
        Command::ImportStart { source_key, profile_id } => format!("source={source_key} profile={profile_id:?}"),
        Command::SpaceCreateFormSubmit { name, profile, .. } => format!("name=\"{name}\" profile={profile:?}"),
        Command::ThemePickerOpen { space_id } => format!("space={space_id:?}"),
        Command::SpaceAppearanceApplyPreset { space_id, page, index } => {
            format!("space={space_id:?} preset=({page},{index})")
        }
        Command::SpaceAppearanceSetScheme { space_id, scheme } => {
            format!("space={space_id:?} scheme={}", scheme.as_str())
        }
        Command::SpaceAppearanceSetOpacity { space_id, opacity } => {
            format!("space={space_id:?} opacity={opacity:.2}")
        }
        Command::SpaceAppearanceSetTexture { space_id, kind, amount } => {
            format!("space={space_id:?} {}={amount:.2}", kind.as_str())
        }
        Command::ShareOpen {
            tab_id,
            space_id,
            folder_id,
        } => format!("tab={tab_id:?} space={space_id:?} folder={folder_id:?}"),
        Command::ShareConfirm {
            display_name,
            dont_ask_again,
            ..
        } => format!("name=\"{display_name}\" dont_ask={dont_ask_again}"),
        Command::DownloadAdd { url, start, .. } => format!("{url} start={start}"),
        Command::DownloadAddFromPage { url, save_as, .. } => format!("{url} save_as={save_as}"),
        Command::DownloadPromptUrl => "prompt".to_string(),
        Command::Custom { args, .. } => {
            if args.is_empty() {
                "no args".to_string()
            } else {
                args.iter()
                    .map(|(k, v)| format!("{k}={v}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            }
        }
        _ => String::new(),
    }
}

impl GalleryCore {
    /// Runs `command` through `invoke` and records the outcome in the stub log.
    fn invoke_logged(&self, command: Command, invoke: impl FnOnce(Command) -> CommandResult) -> CommandResult {
        let name = command.name().to_string();
        let detail = format_command_detail(&command);
        let result = invoke(command);
        let outcome = match &result {
            Ok(()) => CommandLogOutcome::Handled,
            Err(CommandError::UnknownCommand(_)) => CommandLogOutcome::Unhandled,
            Err(error) => CommandLogOutcome::Error(error.to_string()),
        };
        self.record(&name, detail, outcome);
        result
    }
}

impl BrowserCore for GalleryCore {
    fn model(&self) -> BrowserModel {
        self.stub.model()
    }

    fn subscribe(&self) -> Subscription {
        self.stub.subscribe()
    }

    fn invoke(&self, command: Command) -> CommandResult {
        self.invoke_logged(command, |command| self.stub.invoke(command))
    }

    fn invoke_in(&self, window: WindowId, command: Command) -> CommandResult {
        self.invoke_logged(command, |command| self.stub.invoke_in(window, command))
    }

    fn commands(&self) -> Vec<CommandDescriptor> {
        self.stub.commands()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn registry_sections_and_states_have_unique_non_empty_ids() {
        assert!(!GALLERY_SECTIONS.is_empty());
        let mut section_ids = HashSet::new();
        for section in GALLERY_SECTIONS {
            assert!(!section.id.is_empty());
            assert!(!section.title.is_empty());
            assert!(
                section_ids.insert(section.id),
                "duplicate gallery section id `{}`",
                section.id
            );
            assert!(
                !section.states.is_empty(),
                "gallery section `{}` must define at least one state",
                section.id
            );
            let mut state_ids = HashSet::new();
            for state in section.states {
                assert!(!state.id.is_empty());
                assert!(
                    state_ids.insert(state.id),
                    "duplicate state id `{}` in section `{}`",
                    state.id,
                    section.id
                );
            }
        }
        assert!(find_section("theme").is_some());
        assert!(find_section("kit").is_some());
        assert!(find_section("icons").is_some());
        assert!(find_section("declared").is_some());
        assert!(find_section("page").is_some());
        assert!(find_section("keymap").is_some());
        assert!(find_section("missing").is_none());
    }

    #[test]
    fn launch_options_parse_cli_flags_and_resolve_states() {
        let opts = GalleryLaunchOptions::parse_args(
            [
                "--section",
                "page",
                "--state=split",
                "--theme",
                "light",
                "--size=1600x1000",
            ]
            .into_iter()
            .map(String::from),
        );
        assert_eq!(opts.initial_section, "page");
        assert_eq!(opts.resolved_initial_state(), "split");
        assert_eq!(opts.initial_theme, ThemeScheme::Light);
        assert_eq!((opts.window_width, opts.window_height), (1600, 1000));

        // Unknown section or state falls back safely without panicking.
        let fallback = GalleryLaunchOptions::parse_args(
            ["--section=unknown", "--state=nope", "--theme=invalid", "--size=10x10"]
                .into_iter()
                .map(String::from),
        );
        assert_eq!(fallback.initial_section, GALLERY_SECTIONS[0].id);
        assert_eq!(
            fallback.resolved_initial_state(),
            default_state_id(&GALLERY_SECTIONS[0])
        );
        assert_eq!(fallback.initial_theme, ThemeScheme::Dark);
    }

    #[test]
    fn gallery_core_forwards_commands_and_logs_handled_and_unhandled() {
        let core = GalleryCore::new(ThemeScheme::Dark);
        assert_eq!(core.model().theme.scheme, ThemeScheme::Dark);

        assert!(
            core.invoke(Command::ThemeSet {
                scheme: Some(ThemeScheme::Light),
                overrides: None,
            })
            .is_ok()
        );
        assert_eq!(core.model().theme.scheme, ThemeScheme::Light);

        let err = core.invoke(Command::Custom {
            name: "demo.ping".to_string(),
            args: vec![("count".to_string(), "1".to_string())],
        });
        assert!(matches!(err, Err(CommandError::UnknownCommand(_))));

        let log = core.recent_log();
        assert_eq!(log.len(), 2);
        assert_eq!(log[0].command, "theme.set");
        assert_eq!(log[0].outcome, CommandLogOutcome::Handled);
        assert_eq!(log[1].command, "demo.ping");
        assert_eq!(log[1].detail, "count=1");
        assert_eq!(log[1].outcome, CommandLogOutcome::Unhandled);
    }
}
