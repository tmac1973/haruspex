//! The app's commands, registered in groups.
//!
//! One `generate_handler!` over every command builds one closure, which LLVM
//! optimises as a single function that grows with each command (#1515).
//! [`command_groups!`] gives each group its own `generate_handler!` in its
//! own `#[inline(never)]` function, and
//! [`dispatch`] picks the group by command name before handing it the
//! `Invoke`, which a handler takes by value.
//!
//! The groups are listed once, in `lib.rs`'s `command_groups! { … }`. The
//! macro makes each group's handler and its list of names from the same
//! paths, so the two can't drift. `build.rs`, `capabilities_test.rs` and
//! `scripts/check-ipc.mjs` read that block as text; a test here checks their
//! reading against [`crate::COMMAND_GROUPS`].

use std::collections::HashMap;
use std::sync::OnceLock;

use tauri::ipc::Invoke;
use tauri::Wry;

/// One group of commands and the handler that runs them.
pub(crate) struct CommandGroup {
    /// The handler function's name; the tests read it.
    #[cfg_attr(not(test), expect(dead_code))]
    pub name: &'static str,
    /// Command names, as the window invokes them.
    pub commands: &'static [&'static str],
    pub handler: fn(Invoke<Wry>) -> bool,
}

/// `group_fn [ module::path::command, … ]`, any number of times: a handler
/// function per group, and `COMMAND_GROUPS` listing them with their names.
/// Use full module paths, as `generate_handler!` needs them.
macro_rules! command_groups {
    ($($group:ident [ $($($seg:ident)::+),* $(,)? ])*) => {
        $(
            #[inline(never)]
            fn $group(invoke: ::tauri::ipc::Invoke<::tauri::Wry>) -> bool {
                let handler: fn(::tauri::ipc::Invoke<::tauri::Wry>) -> bool =
                    ::tauri::generate_handler![$($($seg)::+),*];
                handler(invoke)
            }
        )*

        /// Every command the app registers, by group.
        pub(crate) const COMMAND_GROUPS: &[$crate::command_groups::CommandGroup] = &[
            $($crate::command_groups::CommandGroup {
                name: stringify!($group),
                commands: &[$($crate::command_groups::last_segment(stringify!($($seg)::+))),*],
                handler: $group,
            }),*
        ];
    };
}

/// The command name in a path as `stringify!` writes it (`a :: b :: c` or
/// `a::b::c`): its last segment, which is what `generate_handler!` matches.
pub(crate) const fn last_segment(path: &'static str) -> &'static str {
    let bytes = path.as_bytes();
    let mut start = bytes.len();
    while start > 0 && bytes[start - 1] != b':' && bytes[start - 1] != b' ' {
        start -= 1;
    }
    let (_, tail) = bytes.split_at(start);
    match std::str::from_utf8(tail) {
        Ok(name) => name,
        Err(_) => panic!("command path is not UTF-8"),
    }
}

/// Which group, by index into [`crate::COMMAND_GROUPS`], owns each command.
fn owners() -> &'static HashMap<&'static str, usize> {
    static OWNERS: OnceLock<HashMap<&'static str, usize>> = OnceLock::new();
    OWNERS.get_or_init(|| {
        let mut owners = HashMap::new();
        for (i, group) in crate::COMMAND_GROUPS.iter().enumerate() {
            for &name in group.commands {
                owners.insert(name, i);
            }
        }
        owners
    })
}

/// The app's `invoke_handler`: hands the call to the group that registers
/// the command, or returns `false` for one no group knows, as a single
/// `generate_handler!` would.
pub(crate) fn dispatch(invoke: Invoke<Wry>) -> bool {
    match owners().get(invoke.message.command()) {
        Some(&i) => (crate::COMMAND_GROUPS[i].handler)(invoke),
        None => false,
    }
}

/// The groups as the text readers see them: `lib.rs`'s `command_groups! {`
/// block, each `name [ path, … ]` with its command names. `build.rs` and
/// `scripts/check-ipc.mjs` read it the same way.
#[cfg(test)]
pub(crate) fn groups_in_source(src: &str) -> Vec<(String, Vec<String>)> {
    let start = src
        .find("\ncommand_groups! {")
        .expect("lib.rs has no command_groups!");
    let body = &src[start + "\ncommand_groups! {".len()..];
    let mut body = &body[..body.find("\n}").expect("command_groups! is not closed")];
    let mut groups = Vec::new();
    while let Some(open) = body.find('[') {
        let close = body.find(']').expect("a command group is not closed");
        let name = body[..open].trim().to_string();
        let commands = body[open + 1..close]
            .split(',')
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .map(|p| p.rsplit("::").next().unwrap().to_string())
            .collect();
        groups.push((name, commands));
        body = &body[close + 1..];
    }
    groups
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn last_segment_reads_either_spacing() {
        assert_eq!(last_segment("a :: b :: c_d"), "c_d");
        assert_eq!(last_segment("a::b::c_d"), "c_d");
        assert_eq!(last_segment("c"), "c");
    }

    #[test]
    fn every_command_is_in_exactly_one_group() {
        let mut seen: HashMap<&str, &str> = HashMap::new();
        for group in crate::COMMAND_GROUPS {
            assert!(!group.commands.is_empty(), "group {} is empty", group.name);
            for &name in group.commands {
                assert!(
                    !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'),
                    "{name:?} in {} is not a command name",
                    group.name
                );
                if let Some(other) = seen.insert(name, group.name) {
                    panic!("{name} is in both {other} and {}", group.name);
                }
            }
        }
        assert!(seen.len() > 500, "found {} commands", seen.len());
        for (&name, &group) in &seen {
            assert_eq!(crate::COMMAND_GROUPS[owners()[name]].name, group);
        }
    }

    #[test]
    fn the_text_readers_see_every_group() {
        let read = groups_in_source(include_str!("lib.rs"));
        let built: Vec<(String, Vec<String>)> = crate::COMMAND_GROUPS
            .iter()
            .map(|g| {
                let names = g.commands.iter().map(|c| c.to_string()).collect();
                (g.name.to_string(), names)
            })
            .collect();
        assert_eq!(read, built);
    }
}
