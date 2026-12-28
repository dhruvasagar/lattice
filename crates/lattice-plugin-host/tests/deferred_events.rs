//! `host-services.defer`: a plugin hands work to its own event handler.
//!
//! Two halves, each against the property that makes it safe to act on:
//! a deferral made on the grammar seam is published addressed to the
//! plugin (its job-owner number, which its events instance shares), and
//! the delivery actor hands a plugin only its own, so no plugin hears, or
//! can forge, another's.
//!
//! Skips when the fixtures weren't built (no `wasm32-wasip2` target).

#![allow(clippy::unwrap_used, clippy::panic)]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use lattice_core::BufferId;
use lattice_grammar::{Args, CommandInvocation, CommandRegistry, GrammarEnv};
use lattice_mode::CapabilitySet;
use lattice_plugin_host::{PluginBudget, PluginHost, PluginManifest, TrustTier};
use lattice_protocol::position::Position;
use lattice_protocol::{CancellationToken, Event, EventKind};
use lattice_runtime::{EventBus, EventFilter, SubscriptionTarget};
use tempfile::TempDir;

fn wasm(path: &'static str) -> Option<&'static str> {
    (!path.is_empty()).then_some(path)
}

/// A deferral made from an ex-command, on the sync grammar seam, is
/// published addressed to the plugin (its job-owner number, which its
/// events instance shares) rather than to the grammar instance, carrying
/// the payload as it was handed over, and marked as one the user asked for.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_grammar_deferral_is_addressed_to_its_plugin() {
    let Some(wasm) = wasm(env!("MULTISEAM_GUEST_WASM")) else {
        eprintln!("SKIP: multiseam fixture not built");
        return;
    };
    let dirs = TempDir::new().unwrap();
    let host = PluginHost::with_dirs(dirs.path().join("cache"), dirs.path().join("data")).unwrap();
    // Owner numbers for two others first, so this plugin's is not its
    // instance id by coincidence.
    host.job_owner("neighbour-a");
    host.job_owner("neighbour-b");
    let component = host.compile(&std::fs::read(wasm).unwrap()).unwrap();
    let manifest = PluginManifest::new("multiseam", Vec::new(), CapabilitySet::empty());
    let bus = Arc::new(EventBus::new());
    let (tx, mut heard) = tokio::sync::mpsc::unbounded_channel::<Event>();
    bus.subscribe(
        EventFilter::kind(EventKind::Deferred),
        SubscriptionTarget::Channel(tx),
    );
    let grammar = host
        .instantiate_grammar_plugin(&component, &manifest, TrustTier::Bundled, &bus, None, None)
        .expect("grammar instantiates");
    let mut commands = CommandRegistry::new();
    grammar.register_all(&mut commands);
    let id = commands.id_by_name("multiseam-defer").unwrap();
    let mut document = lattice_core::Document::from_text("x\n");
    let effect = lattice_grammar::execute_with_env(
        &commands,
        &mut document,
        BufferId(1),
        Position { line: 0, byte: 0 },
        CommandInvocation::of(id).with_args(Args::String("save dev".to_string())),
        &CancellationToken::never(),
        GrammarEnv::default(),
    )
    .expect("the action dispatches");
    assert!(
        matches!(&effect, lattice_grammar::effect::Effect::Echo { text, .. } if text == "deferred"),
        "{effect:?}"
    );

    let owner = host.job_owner("multiseam");
    let event = tokio::time::timeout(Duration::from_secs(5), heard.recv())
        .await
        .expect("published")
        .expect("the bus is open");
    assert!(
        matches!(&event, Event::Deferred { plugin, payload, asked: true }
            if *plugin == owner && payload == b"save dev"),
        "addressed to the plugin ({owner}), carrying the payload, asked: {event:?}"
    );
}

/// A payload past the limit is refused, said so, and not published.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_deferral_past_the_limit_is_refused() {
    let Some(wasm) = wasm(env!("MULTISEAM_GUEST_WASM")) else {
        eprintln!("SKIP: multiseam fixture not built");
        return;
    };
    let dirs = TempDir::new().unwrap();
    let host = PluginHost::with_dirs(dirs.path().join("cache"), dirs.path().join("data")).unwrap();
    let component = host.compile(&std::fs::read(wasm).unwrap()).unwrap();
    let manifest = PluginManifest::new("multiseam", Vec::new(), CapabilitySet::empty());
    let bus = Arc::new(EventBus::new());
    let (tx, mut heard) = tokio::sync::mpsc::unbounded_channel::<Event>();
    bus.subscribe(
        EventFilter::kind(EventKind::Deferred),
        SubscriptionTarget::Channel(tx),
    );
    let grammar = host
        .instantiate_grammar_plugin(&component, &manifest, TrustTier::Bundled, &bus, None, None)
        .expect("grammar instantiates");
    let mut commands = CommandRegistry::new();
    grammar.register_all(&mut commands);
    let id = commands.id_by_name("multiseam-defer").unwrap();
    let mut document = lattice_core::Document::from_text("x\n");
    let effect = lattice_grammar::execute_with_env(
        &commands,
        &mut document,
        BufferId(1),
        Position { line: 0, byte: 0 },
        CommandInvocation::of(id).with_args(Args::String("x".repeat(4 * 1024 * 1024 + 1))),
        &CancellationToken::never(),
        GrammarEnv::default(),
    )
    .expect("the action dispatches");
    assert!(
        matches!(&effect, lattice_grammar::effect::Effect::Echo { text, .. }
            if text.starts_with("error: defer refused")),
        "{effect:?}"
    );
    assert!(heard.try_recv().is_err(), "nothing published");
}

struct Events {
    _dirs: TempDir,
    data_dir: PathBuf,
    host: PluginHost,
    bus: Arc<EventBus>,
    actor: tokio::task::JoinHandle<()>,
}

impl Drop for Events {
    fn drop(&mut self) {
        self.actor.abort();
    }
}

const EVENTS_PLUGIN: &str = "events-fixture";

/// The events fixture, subscribed to its own deferrals (handler 12).
async fn events_plugin(wasm: &str) -> Events {
    let dirs = TempDir::new().unwrap();
    let data_base = dirs.path().join("data");
    let data_dir = data_base.join(EVENTS_PLUGIN).join("data");
    std::fs::create_dir_all(&data_dir).unwrap();
    std::fs::write(data_dir.join("hear-deferred"), "").unwrap();
    let host = PluginHost::with_dirs(dirs.path().join("cache"), &data_base).unwrap();
    host.job_owner("neighbour-a");
    host.job_owner("neighbour-b");
    let component = host.compile(&std::fs::read(wasm).unwrap()).unwrap();
    let manifest = PluginManifest::new(EVENTS_PLUGIN, Vec::new(), CapabilitySet::empty());
    let bus = Arc::new(EventBus::new());
    let (_subs, actor) = host
        .spawn_event_plugin(
            &component,
            &manifest,
            TrustTier::Bundled,
            PluginBudget::event(),
            &bus,
            None,
        )
        .await
        .expect("spawn events plugin");
    Events {
        _dirs: dirs,
        data_dir,
        host,
        bus,
        actor: tokio::spawn(actor.run()),
    }
}

fn recorded(data_dir: &Path) -> Vec<String> {
    std::fs::read_to_string(data_dir.join("received.log"))
        .map(|s| s.lines().map(str::to_string).collect())
        .unwrap_or_default()
}

async fn wait_for(data_dir: &Path, line: &str) -> bool {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while tokio::time::Instant::now() < deadline {
        if recorded(data_dir).iter().any(|l| l == line) {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    false
}

fn deferred(plugin: u32, payload: &str) -> Event {
    Event::Deferred {
        plugin,
        payload: payload.as_bytes().to_vec(),
        asked: false,
    }
}

/// A deferral made inside `register-events`, before the plugin's own
/// subscription is on the bus, is held and heard once it is, not lost.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_deferral_made_while_registering_is_heard() {
    let Some(wasm) = wasm(env!("EVENTS_GUEST_WASM")) else {
        eprintln!("SKIP: events fixture not built");
        return;
    };
    let p = events_plugin(wasm).await;
    assert!(
        wait_for(&p.data_dir, "12:deferred:at-register").await,
        "{:?}",
        recorded(&p.data_dir)
    );
    assert!(recorded(&p.data_dir).contains(&"12:defer:ok".to_string()));
}

/// A plugin's events instance hears what the plugin deferred, and nothing
/// another plugin deferred: one addressed elsewhere is dropped before it
/// reaches the guest.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_plugin_hears_its_own_deferrals_and_no_one_elses() {
    let Some(wasm) = wasm(env!("EVENTS_GUEST_WASM")) else {
        eprintln!("SKIP: events fixture not built");
        return;
    };
    let p = events_plugin(wasm).await;
    let own = p.host.job_owner(EVENTS_PLUGIN);
    p.bus
        .publish(deferred(p.host.job_owner("neighbour-a"), "theirs"));
    // Ordered after it on the same bus, so once this lands the other has
    // been through the filter.
    p.bus.publish(deferred(own, "mine"));
    assert!(
        wait_for(&p.data_dir, "12:deferred:mine").await,
        "{:?}",
        recorded(&p.data_dir)
    );
    let log = recorded(&p.data_dir);
    assert!(
        !log.iter().any(|l| l.contains("theirs")),
        "another plugin's deferral was delivered: {log:?}"
    );
}
