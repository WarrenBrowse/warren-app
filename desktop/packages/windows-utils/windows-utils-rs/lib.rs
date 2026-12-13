#![cfg(target_os = "windows")]

use neon::{prelude::ModuleContext, result::NeonResult};

mod fs;
mod shortcut;
mod tray;

#[neon::main]
fn main(mut cx: ModuleContext<'_>) -> NeonResult<()> {
    cx.export_function("readShortcut", shortcut::read_shortcut)?;
    cx.export_function("pipeIsAdminOwned", fs::pipe_is_admin_owned)?;
    cx.export_function("setTrayIconsHidden", tray::set_tray_icons_hidden)?;

    Ok(())
}
