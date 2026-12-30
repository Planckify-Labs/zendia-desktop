/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Shared UI components used by built-in surfaces and rendered for declarative UI trees.

#![allow(dead_code, unused_imports)]

pub mod activity_loop;
pub mod animated_icon;
pub mod controls;
pub mod declared;
pub mod flags;
pub mod focus_trap;
mod height_glide;
pub mod icon_set;
pub mod icon_table;
pub mod icons;
pub mod interactive;
pub mod key_label;
pub mod liquid;
pub mod list_nav;
pub mod list_row;
pub mod loading;
pub mod morph_popup;
pub mod overlay;
pub mod panel;
pub mod pick_tiles;
pub mod picker;
pub mod popup_presence;
pub mod pressable;
pub mod reveal;
pub mod selection_plate;
pub mod smooth_scroll;
pub mod steady_center;
pub mod text_field;
pub mod tile;
pub mod tile_slider;
pub mod tooltip;
pub mod transitions;
pub mod virtual_list;

pub use activity_loop::{Pace, use_activity_loop, use_pulse};
pub use animated_icon::{AnimatedIcon, IconAnimation};
pub use controls::{IconButton, KitCheckbox, KitChip, KitSlider, KitSwitch};
pub use declared::{DeclaredUi, command_from_action, render_ui_node};
pub use flags::Flag;
pub use focus_trap::{focus_ring_border, handle_modal_tab_key, next_focus_trap_index};
pub use height_glide::HeightGlide;
pub use icon_set::{IconSize, SPACE_ICON_TABLE};
pub use icons::{
    ICON_TABLE, Icon, SpaceIcon, canonical_icon_name, favicon_glyph, icon_entry, icon_exists, space_icon_entry,
};
pub use interactive::{InteractiveFeedback, mix_color, press_scale_for, solid_fill_states, use_interactive_feedback};
pub use key_label::{KeyCap, KeyLabel, parse_key_notation};
pub use liquid::{
    LiquidPress, PressLift, PressWrap, chip_glass, full_box, surface_glass, use_glass_linger_list, use_liquid_press,
    use_surface_theme,
};
pub use list_nav::{
    ListNavAction, ListNavConfig, TYPEAHEAD_TIMEOUT, TypeaheadState, classify_list_key, compute_scroll_into_view_y,
    first_selectable, last_selectable, moved_index, page_step_selectable, scroll_item_into_view, step_selectable,
};
pub use list_row::ListRow;
pub use loading::{IndeterminateBar, Spinner};
pub use morph_popup::MorphPopup;
pub use overlay::{AnchoredPopover, ConfirmationCard, Toast};
pub use panel::{GlassPanel, Pill};
pub use pick_tiles::{PickRow, PickTiles, Pickable};
pub use picker::{PickerGrid, PickerItem, PickerList};
pub use popup_presence::{
    PopupContent, PopupHorizontalAlign, PopupPlacement, PopupPresence, StaggeredRow, anchor_popup_origin,
    clamp_popup_origin, delayed_ease_out, max_popup_height, popup_transform, use_closing_press, use_last_some,
};
pub use pressable::Pressable;
pub use selection_plate::SelectionPlate;
pub use smooth_scroll::{SmoothScroll, use_smooth_scroll};
pub use steady_center::SteadyCenter;
pub use text_field::{
    FieldPressListener, TextField, TextFocusTracker, delete_line_back_range, delete_word_back_range,
    is_text_editing_key, try_use_text_focus, use_provide_text_focus,
};
pub(crate) use tile::enable_event;
pub use tile::{
    CapsuleButton, ControlTile, DiscTone, IconDisc, RoundAction, Segment, Segmented, TILE_GAP, TILE_RADIUS, Tile,
    Vivid, use_vivid,
};
pub use tile_slider::{FillSlider, RangeSlider};
pub use tooltip::{KitTooltip, TooltipKeepClear, estimate_tooltip_size, split_tooltip_shortcut};
pub use transitions::{FadeTransition, SlideDirection, SlideTransition};
pub use virtual_list::{
    DEFAULT_OVERSCAN_PX, VirtualWindow, build_prefix_tops, compute_fixed_window, compute_variable_window,
};
