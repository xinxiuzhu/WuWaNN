use std::fs;

use anyhow::Result;
use wuwann::baseinfo::{RoleDetail, render_role_card};

fn main() -> Result<()> {
    let role = RoleDetail {
        uid: "102308639".to_string(),
        name: "千秋".to_string(),
        level: 0,
        world_level: 0,
        energy_current: None,
        energy_total: None,
    };
    fs::write("ww-role-card.png", render_role_card(&role)?)?;
    println!("wrote ww-role-card.png");
    Ok(())
}
