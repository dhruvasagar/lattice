//! A mode's action handler sees the count the invocation carried.
//!
//! `3g;` is three steps, not one: a mode that owns a counted chord has to be
//! told the count, the same way a grammar action is. The test asserts what
//! the handler was handed, so a dispatcher that drops the count fails here
//! rather than looking like a one-step walk.

#![allow(clippy::unwrap_used)]

use std::sync::{Arc, Mutex};

use lattice_core::Document as CoreDocument;
use lattice_grammar::CommandInvocation;
use lattice_grammar::command::Count;
use lattice_host::dispatch::DispatchOutcome;
use lattice_host::editor::Editor;

const ACTION: &str = "action:test-counted";

/// Register `ACTION` with a handler that records the count it was given.
/// The registration is returned because dropping it unregisters the handler.
fn seat_handler(
    editor: &mut Editor,
) -> (
    Arc<Mutex<Vec<Option<Count>>>>,
    lattice_mode::ActionHandlerRegistration,
    lattice_protocol::ids::CommandId,
) {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut reg = (*editor.registry.load_full()).clone();
    let id = reg.register_action(
        ACTION,
        "test: records its count",
        lattice_grammar::registry::ActionSpec {
            apply: Arc::new(|_| Ok(lattice_grammar::effect::Effect::None)),
            args_schema: vec![],
        },
    );
    editor.registry.store(Arc::new(reg));
    let handlers = editor
        .services
        .get::<lattice_mode::ActionHandlerRegistryHandle>()
        .expect("boot registers the action-handler registry");
    let sink = Arc::clone(&seen);
    let registration = handlers.register(
        id,
        Arc::new(move |ctx| {
            sink.lock().unwrap().push(ctx.count);
            None
        }),
    );
    (seen, registration, id)
}

#[test]
fn a_counted_invocation_hands_its_count_to_the_handler() {
    let mut editor = Editor::boot(CoreDocument::from_text("text\n"));
    let (seen, _registration, id) = seat_handler(&mut editor);

    editor.dispatch_invocation(
        CommandInvocation::of(id).with_count(Count(3)),
        &mut DispatchOutcome::default(),
    );
    editor.dispatch_invocation(CommandInvocation::of(id), &mut DispatchOutcome::default());

    assert_eq!(*seen.lock().unwrap(), vec![Some(Count(3)), None]);
}
