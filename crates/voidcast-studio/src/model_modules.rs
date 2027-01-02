// Shared, non-window module declarations. Keep the OSC loopback example
// on the exact same model as Studio, without compiling the UI into it.
pub mod autoshow;
pub mod dmx;
pub mod fx;
pub mod scene_packs;
pub mod i18n;
pub mod lyrics;
pub mod msg;
pub mod network;
pub mod preferences;
pub mod real_midi;
pub mod real_net_sync;
pub mod resolume;
mod runtime_tools;
mod show_limits;
pub mod smart_assist;
pub mod theme;
#[cfg_attr(not(feature = "gpui-ui"), allow(dead_code, unused_imports))]
mod timecode;
pub mod workspace;
