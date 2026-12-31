use crate::public_content::{
    PublicContentServiceHandle,
    command::{ReportKind, commands_for},
};
use nuono_plugin::Command;

pub fn commands(service: PublicContentServiceHandle) -> Vec<Command> {
    commands_for(ReportKind::Calendar, service)
}
