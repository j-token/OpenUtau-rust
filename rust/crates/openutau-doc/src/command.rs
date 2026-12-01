use std::any::Any;

use openutau_core::ustx::{PartId, UProject, ValidateOptions};

/// An undoable edit of the project. `execute` and `unexecute` must have exactly opposite effects,
/// so a group of commands can be undone in reverse order and redone in order.
pub trait UCommand: Any {
    fn execute(&mut self, project: &mut UProject);
    fn unexecute(&mut self, project: &mut UProject);

    /// What validation the command needs afterwards. The default validates everything.
    fn validate_options(&self) -> ValidateOptions {
        ValidateOptions::default()
    }

    /// Silent commands are not logged.
    fn silent(&self) -> bool {
        false
    }

    /// The part the command edits, for subscribers that redraw only that part.
    fn part_id(&self) -> Option<PartId> {
        None
    }

    /// Called on the last command of a closed undo group with all of the group's commands;
    /// returns the single command replacing them, as `UCommand.CanMerge`/`Merge` do.
    fn merge(&self, _commands: &[Box<dyn UCommand>], _project: &mut UProject) -> Option<Box<dyn UCommand>> {
        None
    }

    /// The text of the original `ToString`, used in logs.
    fn description(&self) -> String;
}

impl dyn UCommand {
    pub fn downcast_ref<T: UCommand>(&self) -> Option<&T> {
        (self as &dyn Any).downcast_ref::<T>()
    }

    pub fn is<T: UCommand>(&self) -> bool {
        (self as &dyn Any).is::<T>()
    }
}

impl std::fmt::Debug for dyn UCommand {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.description())
    }
}

pub struct UCommandGroup {
    /// Identity used for the saved and autosaved points.
    pub(crate) id: u64,
    pub name_key: Option<String>,
    pub defer_validate: bool,
    pub commands: Vec<Box<dyn UCommand>>,
}

impl UCommandGroup {
    pub(crate) fn new(id: u64, name_key: Option<String>, defer_validate: bool) -> Self {
        UCommandGroup { id, name_key, defer_validate, commands: Vec::new() }
    }

    pub(crate) fn merge(&mut self, project: &mut UProject) {
        let merged = match self.commands.last() {
            Some(last) => last.merge(&self.commands, project),
            None => None,
        };
        if let Some(merged) = merged {
            self.commands.clear();
            self.commands.push(merged);
        }
    }
}

impl std::fmt::Display for UCommandGroup {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.commands.first() {
            None => f.write_str("No op"),
            Some(first) => f.write_str(&first.description()),
        }
    }
}
