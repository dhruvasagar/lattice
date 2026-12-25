//! `layout`: arrange a tab's panes.
//!
//! Presets re-tile the panes a tab already has (`:layout main-left`);
//! layout files (`<name>.toml`, the user's and the project's) say what each
//! pane shows; `:layout-next` / `<C-w><Space>` cycle through them.
//! Everything hangs off `layout-mode`, so `:set layout.enabled=false` and
//! `:plugin-unload layout` each take the whole surface with them.
//!
//! The plugin reads the tab from `layout.snapshot` and hands back an
//! `apply-layout`; the host owns the pane tree and applies it. Design:
//! `docs/dev/architecture/layout.md`.

// The manifest is embedded in the component, so there is no `plugin.toml`.
//   - `fs:write:{config}/layouts` and `fs:write:{project}/.lattice/layouts`:
//     the two layouts directories, and nothing else of either. Write, for
//     `:layout-save` and `:layout-delete`; a write grant reads too.
//   - `proc:spawn`: a layout's `terminal cargo watch` pane runs a program.
//     Only the user's own layouts run one; a project's command panes are
//     held back, since a project's files can arrive in a cloned repository.
lattice_plugin_sdk::manifest!(
    r#"
id = "layout"
provides = ["grammar", "picker-source", "modes", "config", "help", "events"]
default_modes = ["layout-mode"]
capabilities = [
    "fs:write:{config}/layouts",
    "fs:write:{project}/.lattice/layouts",
    "proc:spawn",
]
"#
);

/// The world's bindings, in a module of their own so the allow below
/// reaches the generated code and nothing written here: `on-event` takes
/// its event flattened into more arguments than clippy's limit.
#[allow(clippy::too_many_arguments)]
mod bindings {
    wit_bindgen::generate!({
        world: "layout-plugin",
        path: "../../crates/lattice-wit/wit",
    });
}
use bindings::*;

use std::cell::RefCell;
use std::collections::HashMap;

use exports::lattice::plugin_host::grammar_callbacks::Guest as GrammarCallbacks;
use exports::lattice::plugin_host::picker_source::{CandidatePair, Guest as PickerSource};
use lattice::plugin_host::buffer::Document;
use lattice::plugin_host::config::{ConfigSchema, ConfigValue, OptionType, SchemaNode, ValueNode};
use lattice::plugin_host::layout::{self as host_layout, PaneInfo, TabSnapshot};
use lattice::plugin_host::modes::{
    ActivationPolicy, BindingMode, ModeCapabilities, ModeDeclaration, ModeKeymapBinding, ModeKind,
};
use lattice::plugin_host::project::{self, ProjectKind};
use lattice::plugin_host::tree_sitter::TreeSnapshot;
use lattice::plugin_host::types::{
    ActionContext, ApplyLayoutPayload, ApplyTarget, ArgDefault, ArgKind, ArgSpec, ArgValue, Args,
    BufferRef, ConfirmPayload, EchoLevel, EchoPayload, Effect, EventFilter, EventKind,
    ExCommandContext, ExCommandSpec, LatencyClass, LayoutNode, LayoutNodeKind, LayoutPane,
    LayoutSplit, LayoutTab, MotionContext, MotionResult, OpenPickerPayload,
    OpenSyntheticBufferPayload, OperatorContext, PaneContent, PickerAcceptOutcome, PickerContext,
    Range, RoutingPayload, Size as WitSize, SplitOrientation, SurfaceForm, TabVersion,
    TextObjectContext,
};
use lattice::plugin_host::{config, grammar, help, host_services, modes};

mod deferred;
mod files;
mod picker;
mod presets;
mod save;

use deferred::{Job, Said};
use files::{Content, LayoutFile};
use presets::{Given, Node, Preset, Size};
use save::Holding;

const MODE_ID: &str = "layout-mode";
/// The major of a held pane: a project layout's command, waiting for `<CR>`.
const PENDING_MODE: &str = "layout-pending-mode";
/// The `<Tab>` completion for `:layout`'s argument.
const PRESET_NAMES: &str = "gen:layout-presets";
const MAIN_SIZE: &str = "main-size";
const MAIN_SIZE_DEFAULT: &str = "60%";
const CYCLE: &str = "cycle";

const CB_PARSE_NAME: u32 = 1;
const CB_PARSE_NONE: u32 = 2;
const CB_LAYOUT: u32 = 10;
const CB_NEXT: u32 = 11;
const CB_PREV: u32 = 12;
const CB_LAYOUT_TAB: u32 = 13;
const CB_RUN_PENDING: u32 = 14;
const CB_SAVE: u32 = 15;
const CB_SAVE_PROJECT: u32 = 16;
const CB_DELETE: u32 = 17;
const CB_DELETE_FILE: u32 = 18;

/// The action a delete's confirm runs on `y`, with the file's path.
const DELETE_FILE: &str = "layout-delete-file";

/// Which layouts directory a file came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Origin {
    /// The user's own, `<config>/layouts`.
    User,
    /// The project's, `<project>/.lattice/layouts`: its files may have
    /// arrived in a cloned repository, so its command panes do not run.
    Project,
}

/// A layout file in one of the layouts directories.
#[derive(Debug, Clone)]
struct Found {
    name: String,
    path: String,
    origin: Origin,
    /// What a relative `file` in it resolves against: its own project for a
    /// project layout, the active buffer's project for the user's.
    base: String,
}

thread_local! {
    /// The command each held pane's buffer stands for, by buffer name, and
    /// the text that buffer was seeded with. What runs is the command here,
    /// never the buffer's text; and `<CR>` runs it only in a buffer whose
    /// text is still exactly that, so what the user read is what runs, even
    /// if something else made a buffer of the same name first.
    static HELD: RefCell<HashMap<String, Held>> = RefCell::new(HashMap::new());

    /// What each tab was last given, by tab id: where `:layout-next` steps
    /// from. Keyed by id, not position, so it follows a tab when one before
    /// it closes. A closed tab's entry is never read again.
    static LAST: RefCell<HashMap<u32, Given>> = RefCell::new(HashMap::new());
}

/// The layout `tab` has, as far as this plugin knows: the one it was last
/// given if that took, else the one before.
fn current_layout(tab: &TabSnapshot) -> Option<String> {
    LAST.with(|last| presets::known_layout(last.borrow().get(&tab.id), tab.shape))
}

/// `layout.enabled`, the switch for `layout-mode`. The mode takes the key
/// with it; the commands read the switch themselves, so the whole surface
/// goes when it is off.
fn mode_is_off() -> bool {
    config::get_option("enabled").is_some_and(|v| v == "false")
}

fn off_echo() -> Effect {
    echo(
        EchoLevel::Info,
        "layout: layout-mode is off (`:set layout.enabled=true` turns it on)",
    )
}

/// The layout files in `dir`, by name: its own `.toml` files. A directory
/// that is not there holds none.
fn files_in(dir: &str) -> Result<Vec<(String, String)>, String> {
    let paths = host_services::list_dir(dir)?;
    Ok(paths
        .into_iter()
        .filter_map(|path| {
            let file = path.rsplit(['/', '\\']).next()?;
            let name = files::layout_name(file)?.to_string();
            Some((name, path))
        })
        .collect())
}

/// The layout files a tab can use, and why a layouts directory could not be
/// listed, for the messages that list layouts.
#[derive(Debug, Default)]
struct Listing {
    found: Vec<Found>,
    unread: Vec<String>,
}

/// Every layout file `tab` can use: the user's, and those of the active
/// buffer's project. Read when asked, so an edited file is current the next
/// time without a reload.
fn found_layouts(tab: &TabSnapshot) -> Listing {
    let active = tab.panes.iter().find(|p| p.active).or(tab.panes.first());
    let project = active.and_then(|pane| project::root_for_buffer(u64::from(pane.buffer)));
    let base = project.as_ref().map(|p| p.root.clone()).unwrap_or_default();
    let mut unread = Vec::new();
    let mut list = |dir: String| match files_in(&dir) {
        Ok(files) => files,
        Err(err) => {
            unread.push(err);
            Vec::new()
        }
    };
    let user = host_services::config_dir()
        .map(|dir| list(format!("{dir}/layouts")))
        .unwrap_or_default();
    // Only a project found by its marker: a directory the editor merely
    // started in is not a project whose `.lattice/` should apply.
    let project = project.filter(|p| p.kind == ProjectKind::Marker).map(|p| {
        let files = list(format!("{}/.lattice/layouts", p.root));
        (p.root, files)
    });
    Listing {
        found: merge(user, project, &base),
        unread,
    }
}

/// The user's layout files and the project's, as one list by name: the
/// project's wins a name both have, since it is the more specific. A user
/// layout's relative files resolve against `base`, the project the user is
/// in; a project layout's against its own root.
fn merge(
    user: Vec<(String, String)>,
    project: Option<(String, Vec<(String, String)>)>,
    base: &str,
) -> Vec<Found> {
    let mut out: Vec<Found> = user
        .into_iter()
        .map(|(name, path)| Found {
            name,
            path,
            origin: Origin::User,
            base: base.to_string(),
        })
        .collect();
    if let Some((root, files)) = project {
        for (name, path) in files {
            out.retain(|found| found.name != name);
            out.push(Found {
                name,
                path,
                origin: Origin::Project,
                base: root.clone(),
            });
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

fn echo(level: EchoLevel, text: impl Into<String>) -> Effect {
    Effect::Echo(EchoPayload {
        level,
        text: text.into(),
    })
}

/// The active tab, from the snapshot the editor last published; the reason
/// when there is none to read.
fn active_tab() -> Result<TabSnapshot, &'static str> {
    let snapshot = host_layout::snapshot().ok_or("layout: the editor's panes are not readable")?;
    let at = snapshot.active_tab as usize;
    snapshot
        .tabs
        .into_iter()
        .nth(at)
        .ok_or("layout: no active tab")
}

/// `layout.main-size`, and a warning when it does not read as a size.
fn main_size() -> (Size, Option<Effect>) {
    let fallback = presets::parse_main_size(MAIN_SIZE_DEFAULT).unwrap_or(Size::Fraction(0.6));
    let Some(text) = config::get_option(MAIN_SIZE) else {
        return (fallback, None);
    };
    match presets::parse_main_size(&text) {
        Some(size) => (size, None),
        None => (
            fallback,
            Some(echo(
                EchoLevel::Warn,
                format!(
                    "layout: layout.main-size `{text}` is not a size (`60%` or a number of \
                     cells); using {MAIN_SIZE_DEFAULT}"
                ),
            )),
        ),
    }
}

/// `layout.cycle`'s names that name a layout (a preset or one of `found`),
/// and a warning naming the rest.
fn cycle(found: &[Found]) -> (Vec<String>, Option<Effect>) {
    let names: Vec<String> = match config::get_option_value(CYCLE) {
        Some(value) => match value.nodes.get(value.root as usize) {
            Some(ValueNode::List(items)) => items
                .iter()
                .filter_map(|i| match value.nodes.get(*i as usize) {
                    Some(ValueNode::String(s)) => Some(s.clone()),
                    _ => None,
                })
                .collect(),
            _ => Vec::new(),
        },
        None => default_cycle(),
    };
    // A name listed twice is stepped through once, at its first place;
    // otherwise the cycle could never leave the loop between the two.
    let mut seen = std::collections::HashSet::new();
    let names: Vec<String> = names
        .into_iter()
        .filter(|n| seen.insert(n.clone()))
        .collect();
    let (known, unknown): (Vec<String>, Vec<String>) = names
        .into_iter()
        .partition(|n| Preset::named(n).is_some() || found.iter().any(|f| &f.name == n));
    let warning = (!unknown.is_empty()).then(|| {
        echo(
            EchoLevel::Warn,
            format!(
                "layout: layout.cycle names no layout called {}",
                unknown
                    .iter()
                    .map(|n| format!("`{n}`"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        )
    });
    (known, warning)
}

fn default_cycle() -> Vec<String> {
    Preset::ALL.iter().map(|p| p.name().to_string()).collect()
}

/// Every layout's name, for messages: the presets, then the files, then any
/// layouts directory that could not be listed.
fn layout_list(listing: &Listing) -> String {
    let presets = Preset::ALL
        .iter()
        .map(|p| p.name())
        .collect::<Vec<_>>()
        .join(", ");
    let mut text = format!("presets: {presets}");
    if !listing.found.is_empty() {
        let files = listing
            .found
            .iter()
            .map(|f| f.name.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        text.push_str(&format!("; files: {files}"));
    }
    for err in &listing.unread {
        text.push_str(&format!("; {err}"));
    }
    text
}

/// `:layout <name>` and `:layout-tab <name>`: [`apply_named`] on the active
/// tab, a refusal as a warning.
fn apply(name: &str, target: ApplyTarget) -> Vec<Effect> {
    let tab = match active_tab() {
        Ok(tab) => tab,
        Err(reason) => return vec![echo(EchoLevel::Warn, reason)],
    };
    let listing = found_layouts(&tab);
    apply_named(name, &tab, &listing, target, false)
        .unwrap_or_else(|reason| vec![echo(EchoLevel::Warn, reason)])
}

/// Apply the layout called `name`: a layout file, which wins the name, or a
/// preset, which re-tiles the panes the tab already has and so applies to
/// the current tab only. `first_tab_only` keeps a file to its first tab.
/// `Err` says why nothing was applied.
fn apply_named(
    name: &str,
    tab: &TabSnapshot,
    listing: &Listing,
    target: ApplyTarget,
    first_tab_only: bool,
) -> Result<Vec<Effect>, String> {
    if let Some(file) = listing.found.iter().find(|f| f.name == name) {
        return apply_file(file, tab, target, first_tab_only);
    }
    let Some(preset) = Preset::named(name) else {
        return Err(format!(
            "layout: no layout called `{name}` ({})",
            layout_list(listing)
        ));
    };
    if matches!(target, ApplyTarget::NewTab) {
        return Err(format!(
            "layout: `{name}` arranges the panes a tab has; a new tab has none \
             (`:layout {name}` arranges this one)"
        ));
    }
    let (main, warning) = main_size();
    let ids: Vec<u32> = tab.panes.iter().map(|p| p.id).collect();
    if ids.is_empty() {
        return Err("layout: this tab has no panes".to_string());
    }
    let active = tab.panes.iter().position(|p| p.active).unwrap_or(0);
    let mut nodes = Vec::new();
    flatten(
        &preset.arrange(&ids, active, main),
        None,
        &mut nodes,
        &mut |id: &u32| PaneContent::Existing(*id),
    );
    remember(tab, name);
    let mut effects: Vec<Effect> = warning.into_iter().collect();
    effects.push(Effect::ApplyLayout(ApplyLayoutPayload {
        tabs: vec![LayoutTab {
            // Kept: re-tiling a tab is not renaming it.
            label: tab.label.clone(),
            nodes,
        }],
        target: ApplyTarget::CurrentTab,
        // The panes above are the ones the snapshot held. If the tab has
        // changed since (a split in the same mapping, say), applying would
        // drop the new pane, so the host refuses instead.
        if_unchanged: Some(TabVersion {
            tab: tab.id,
            shape: tab.shape,
        }),
    }));
    Ok(effects)
}

/// Record `name` as the layout `tab` was given, for the cycle to step from.
fn remember(tab: &TabSnapshot, name: &str) {
    let given = Given {
        name: name.to_string(),
        over: tab.shape,
        before: current_layout(tab),
    };
    LAST.with(|last| last.borrow_mut().insert(tab.id, given));
}

/// Apply the layout file `file`: its panes open what they name, replacing
/// the current tab's (the first of its tabs; the rest open after it), or in
/// new tabs. `Err` names the file and, for one that does not read, the line
/// at fault; nothing changes.
fn apply_file(
    file: &Found,
    tab: &TabSnapshot,
    target: ApplyTarget,
    first_tab_only: bool,
) -> Result<Vec<Effect>, String> {
    let refused = |err: String| format!("layout: {}: {err}", file.path);
    let text = host_services::read_file(&file.path).map_err(refused)?;
    let mut layout = files::parse(&text).map_err(refused)?;
    if first_tab_only {
        layout.tabs.truncate(1);
    }
    let home = std::env::var("HOME").ok();
    let (tabs, held) = lower(&layout, file, home.as_deref());
    if matches!(target, ApplyTarget::CurrentTab) {
        remember(tab, &file.name);
    }
    let mut effects = Vec::new();
    // Before the layout, so a refusal from the host is the message left.
    if !held.is_empty() {
        HELD.with(|map| {
            let mut map = map.borrow_mut();
            for line in &held {
                map.insert(
                    held_name(line),
                    Held {
                        line: line.clone(),
                        text: held_text(line),
                    },
                );
            }
        });
        effects.push(echo(
            EchoLevel::Info,
            format!(
                "layout: `{}` is this project's, so its commands wait in their panes \
                 (<CR> in one runs it): {}",
                file.name,
                held.iter()
                    .map(|c| format!("`{c}`"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        ));
    }
    effects.push(Effect::ApplyLayout(ApplyLayoutPayload {
        tabs,
        target,
        // The layout names no pane the tab has, so a tab that changed since
        // the snapshot loses nothing to it.
        if_unchanged: None,
    }));
    Ok(effects)
}

/// A held command and what its pane says.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Held {
    line: String,
    text: String,
}

/// A command as it is held: its words, one space apart. A command splits
/// on whitespace when it runs, so this is what runs, and a run of spaces
/// cannot push part of it out of sight.
fn held_line(line: &str) -> String {
    line.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The buffer a held `line` waits in. Named by the command, so the same
/// command is the same buffer.
fn held_name(line: &str) -> String {
    format!("*layout: {line}*")
}

/// The widest a line of a held command is shown, so all of it fits a
/// narrow pane without scrolling sideways.
const HELD_WIDTH: usize = 60;

/// What a held pane says: the whole command, wrapped at word boundaries,
/// each line indented. It depends on the command alone, so every layout
/// holding the same command seeds the same text.
fn held_text(line: &str) -> String {
    let mut shown = String::new();
    let mut width = 0;
    for word in line.split(' ') {
        if width > 0 && width + 1 + word.chars().count() > HELD_WIDTH {
            shown.push_str("\n   ");
            width = 0;
        }
        shown.push(' ');
        shown.push_str(word);
        width += 1 + word.chars().count();
    }
    format!(
        "This pane runs a command from this project's layouts:\n\n   {shown}\n\n\
         A project's layouts can come in a repository you cloned, so their\n\
         commands wait for you. <CR> runs it in this pane.\n"
    )
}

/// `doc`'s whole text, line by line.
fn text_of(doc: &Document) -> String {
    (0..doc.line_count())
        .filter_map(|n| doc.line(n))
        .map(|line| format!("{line}\n"))
        .collect()
}

/// `layout`'s tabs as `apply-layout`'s, each pane showing what it names,
/// and the commands held back: a project layout's command panes wait in a
/// `layout-pending-mode` buffer for `<CR>`, since its files may have
/// arrived in a cloned repository.
fn lower(layout: &LayoutFile, file: &Found, home: Option<&str>) -> (Vec<LayoutTab>, Vec<String>) {
    let mut held = Vec::new();
    let tabs = layout
        .tabs
        .iter()
        .map(|t| {
            let mut nodes = Vec::new();
            flatten(
                &t.root,
                None,
                &mut nodes,
                &mut |content: &Content| match content {
                    Content::File(path) => {
                        PaneContent::File(files::resolve_file(path, &file.base, home))
                    }
                    Content::Buffer(name) => PaneContent::Buffer(BufferRef::Name(name.clone())),
                    Content::Command(line) if file.origin == Origin::Project => {
                        let line = held_line(line);
                        held.push(line.clone());
                        PaneContent::Synthetic(OpenSyntheticBufferPayload {
                            name: held_name(&line),
                            mode_id: PENDING_MODE.to_string(),
                            content: Some(held_text(&line)),
                            cursor: None,
                            activate_minor: None,
                        })
                    }
                    Content::Command(line) => PaneContent::Command(line.clone()),
                    Content::Empty => PaneContent::Empty,
                },
            );
            LayoutTab {
                label: t.label.clone(),
                nodes,
            }
        })
        .collect();
    (tabs, held)
}

/// `<CR>` in a held pane: run its command there. The tab is handed back as
/// the snapshot has it, every pane kept, with this one's content now the
/// command, so the host runs it in this pane as it runs any layout's.
fn run_pending(doc: &Document) -> Vec<Effect> {
    let tab = match active_tab() {
        Ok(tab) => tab,
        Err(reason) => return vec![echo(EchoLevel::Warn, reason)],
    };
    let Some(pane) = tab.panes.iter().find(|p| p.active) else {
        return vec![echo(EchoLevel::Warn, "layout: no pane has focus")];
    };
    let held = pane
        .name
        .as_ref()
        .filter(|_| pane.major.as_deref() == Some(PENDING_MODE))
        .and_then(|name| HELD.with(|held| held.borrow().get(name).cloned()));
    let Some(Held { line, text }) = held else {
        return vec![echo(
            EchoLevel::Info,
            "layout: this pane holds no command to run",
        )];
    };
    if text_of(doc) != text {
        return vec![echo(
            EchoLevel::Warn,
            "layout: this pane does not say what it would run; run its layout again",
        )];
    }
    let Some(nodes) = with_command(&tab.nodes, pane.id, &line) else {
        return vec![echo(
            EchoLevel::Warn,
            "layout: this pane is not in the tab's layout",
        )];
    };
    vec![Effect::ApplyLayout(ApplyLayoutPayload {
        tabs: vec![LayoutTab {
            label: tab.label.clone(),
            nodes,
        }],
        target: ApplyTarget::CurrentTab,
        // Every other pane is named as the snapshot saw it; a tab that has
        // changed since would lose its new pane, so the host refuses.
        if_unchanged: Some(TabVersion {
            tab: tab.id,
            shape: tab.shape,
        }),
    })]
}

/// `nodes` with pane `pane`'s content replaced by `line`, run as a
/// command, and focus on it; `None` when no node is that pane.
fn with_command(nodes: &[LayoutNode], pane: u32, line: &str) -> Option<Vec<LayoutNode>> {
    let mut nodes = nodes.to_vec();
    let mut found = false;
    for node in &mut nodes {
        if let LayoutNodeKind::Pane(leaf) = &mut node.kind {
            let here = matches!(leaf.content, PaneContent::Existing(id) if id == pane);
            if here {
                leaf.content = PaneContent::Command(line.to_string());
                found = true;
            }
            leaf.focus = here;
        }
    }
    found.then_some(nodes)
}

/// Where a save writes: the user's layouts, or the project's.
#[derive(Clone, Copy, PartialEq, Eq)]
enum SaveInto {
    User,
    Project,
}

/// `:layout-save <name>` / `:layout-save-project <name>`: the active tab as
/// a layout file, `<name>.toml` in the user's or the active buffer's
/// project's layouts directory. One that is there is replaced only with
/// `!`.
///
/// A held pane's command is saved into a project's layouts, where it is
/// held again, but not into the user's: there it would run straight away
/// the next time, so a command from a cloned repository that was never run
/// would become one of the user's own. It is saved empty, and the echo
/// says so.
fn save_layout(name: &str, bang: bool, into: SaveInto) -> Vec<Effect> {
    let command = match into {
        SaveInto::User => "layout-save",
        SaveInto::Project => "layout-save-project",
    };
    if let Err(reason) = save::check_name(name) {
        return vec![echo(EchoLevel::Warn, reason)];
    }
    let tab = match active_tab() {
        Ok(tab) => tab,
        Err(reason) => return vec![echo(EchoLevel::Warn, reason)],
    };
    let active = tab.panes.iter().find(|p| p.active).or(tab.panes.first());
    let project = active.and_then(|pane| project::root_for_buffer(u64::from(pane.buffer)));
    let dir = match into {
        SaveInto::Project => match project.as_ref().filter(|p| p.kind == ProjectKind::Marker) {
            Some(p) => format!("{}/.lattice/layouts", p.root),
            None => {
                return vec![echo(
                    EchoLevel::Warn,
                    "layout: this buffer is in no project to save a layout into \
                     (`:layout-save` saves it as your own)",
                )];
            }
        },
        SaveInto::User => match host_services::config_dir() {
            Some(dir) => format!("{dir}/layouts"),
            None => {
                return vec![echo(
                    EchoLevel::Warn,
                    "layout: no config directory to save a layout into",
                )];
            }
        },
    };
    let path = format!("{dir}/{name}.toml");
    let refused =
        format!("layout: `{name}` is already saved ({path}); `:{command}! {name}` replaces it");
    if !bang && files_in(&dir).is_ok_and(|files| files.iter().any(|(n, _)| n == name)) {
        return vec![echo(EchoLevel::Warn, refused)];
    }
    let holding = |pane: &PaneInfo| -> Holding {
        if pane.major.as_deref() != Some(PENDING_MODE) {
            return Holding::Not;
        }
        let line = pane
            .name
            .as_ref()
            .and_then(|name| HELD.with(|held| held.borrow().get(name).map(|h| h.line.clone())));
        match (into, line) {
            (SaveInto::Project, Some(line)) => Holding::Keep(line),
            _ => Holding::Drop,
        }
    };
    // Only a project found by its marker: a path saved relative to the
    // directory the editor started in would open another file, or none,
    // from anywhere else.
    let base = project
        .as_ref()
        .filter(|p| p.kind == ProjectKind::Marker)
        .map(|p| p.root.clone());
    let captured = match save::capture(
        &tab.nodes,
        &tab.panes,
        tab.label.as_deref(),
        base.as_deref(),
        &holding,
    ) {
        Ok(captured) => captured,
        Err(reason) => return vec![echo(EchoLevel::Warn, reason)],
    };
    let not_kept = tab
        .panes
        .iter()
        .filter(|p| matches!(holding(p), Holding::Drop))
        .count();
    let mut said = format!("layout: saved `{name}` ({path})");
    if Preset::named(name).is_some() {
        said.push_str(&format!("; it takes the place of the `{name}` preset"));
    }
    if into == SaveInto::User
        && found_layouts(&tab)
            .found
            .iter()
            .any(|f| f.name == name && f.origin == Origin::Project)
    {
        said.push_str(&format!("; this project's own `{name}` still wins here"));
    }
    let mut done = vec![Said::info(said)];
    done.extend(
        captured
            .left_empty
            .into_iter()
            .map(|why| Said::warn(format!("layout: {why}"))),
    );
    if not_kept > 0 {
        done.push(Said::warn(match into {
            SaveInto::User => format!(
                "layout: {not_kept} pane(s) holding a project's command saved empty: \
                 a command from a project's layouts is not made one of yours"
            ),
            SaveInto::Project => format!(
                "layout: {not_kept} waiting pane(s) saved empty: their command is no \
                 longer known"
            ),
        }));
    }
    let failed = format!("layout: `{name}` not saved");
    let job = Job::Save {
        dir,
        path,
        text: captured.text,
        replace: bang,
        refused,
        failed: failed.clone(),
        done,
    };
    if let Err(reason) = host_services::defer(&job.encode()) {
        return vec![echo(EchoLevel::Warn, format!("{failed}: {reason}"))];
    }
    // The tab is the layout now, whatever the disk does with the file.
    remember(&tab, name);
    Vec::new()
}

/// `:layout-delete <name>`: ask, naming the file, then delete the layout
/// file `:layout <name>` would use.
fn delete_layout(name: &str) -> Vec<Effect> {
    let tab = match active_tab() {
        Ok(tab) => tab,
        Err(reason) => return vec![echo(EchoLevel::Warn, reason)],
    };
    let listing = found_layouts(&tab);
    match listing.found.iter().find(|f| f.name == name) {
        Some(found) => vec![Effect::Confirm(ConfirmPayload {
            prompt: format!("Delete layout `{name}` ({})?", found.path),
            yes_action: DELETE_FILE.to_string(),
            no_action: None,
            // Positional, against `layout-delete-file`'s schema: the
            // dialog carries it to the yes as that command's `path`.
            args: Args::List(vec![ArgValue::String(found.path.clone())]),
        })],
        None if Preset::named(name).is_some() => vec![echo(
            EchoLevel::Info,
            format!("layout: `{name}` is a preset, not a file to delete"),
        )],
        None => vec![echo(
            EchoLevel::Warn,
            format!(
                "layout: no layout file `{name}` to delete ({})",
                layout_list(&listing)
            ),
        )],
    }
}

/// What a delete's confirm runs on `y`: delete `path`, only if it is one of
/// the layout files the tab can see, so whoever names this command it
/// deletes layouts and nothing else.
fn delete_file(path: &str) -> Vec<Effect> {
    let tab = match active_tab() {
        Ok(tab) => tab,
        Err(reason) => return vec![echo(EchoLevel::Warn, reason)],
    };
    let Some(found) = found_layouts(&tab)
        .found
        .into_iter()
        .find(|f| f.path == path)
    else {
        return vec![echo(
            EchoLevel::Warn,
            format!("layout: `{path}` is not a layout file to delete"),
        )];
    };
    let mut said = format!("layout: deleted `{}` ({path})", found.name);
    // What wins the name once this file is gone: only a project's file
    // hides another, the user's of the same name.
    let next = match found.origin {
        Origin::Project => host_services::config_dir()
            .and_then(|dir| files_in(&format!("{dir}/layouts")).ok())
            .and_then(|files| files.into_iter().find(|(n, _)| *n == found.name)),
        Origin::User => None,
    };
    if let Some((_, next)) = next {
        said.push_str(&format!("; `{}` is now {next}", found.name));
    }
    let failed = format!("layout: `{}` not deleted", found.name);
    let job = Job::Delete {
        path: found.path,
        failed: failed.clone(),
        done: vec![Said::info(said)],
    };
    match host_services::defer(&job.encode()) {
        Ok(()) => Vec::new(),
        Err(reason) => vec![echo(EchoLevel::Warn, format!("{failed}: {reason}"))],
    }
}

/// The handler that hears this plugin's own deferrals.
const ON_DEFERRED: u32 = 1;

/// Do what a deferral asks: the disk work a save or a delete left for
/// here, then say how it went.
fn run_job(job: Job) -> Vec<Effect> {
    let say = |said: Vec<Said>| -> Vec<Effect> {
        said.into_iter()
            .map(|s| {
                let level = if s.warn {
                    EchoLevel::Warn
                } else {
                    EchoLevel::Info
                };
                echo(level, s.text)
            })
            .collect()
    };
    match job {
        Job::Save {
            dir,
            path,
            text,
            replace,
            refused,
            failed,
            done,
        } => {
            // Checked again here: the command checked before it deferred,
            // and a file can arrive in between.
            if !replace && host_services::read_file(&path).is_ok() {
                return vec![echo(EchoLevel::Warn, refused)];
            }
            match host_services::make_dir(&dir)
                .and_then(|()| host_services::write_file(&path, &text))
            {
                Ok(()) => say(done),
                Err(reason) => vec![echo(EchoLevel::Warn, format!("{failed}: {reason}"))],
            }
        }
        Job::Delete { path, failed, done } => match host_services::delete_file(&path) {
            Ok(()) => say(done),
            Err(reason) => vec![echo(EchoLevel::Warn, format!("{failed}: {reason}"))],
        },
    }
}

/// Step the active tab through `layout.cycle`, naming where it landed. A
/// layout that cannot be applied (a file that does not read) is stepped over
/// with a warning, so one broken file does not hold the cycle in place. A
/// file arranges the current tab only: its first tab, so stepping through
/// it again does not open its others again.
fn cycle_step(forward: bool) -> Vec<Effect> {
    let tab = match active_tab() {
        Ok(tab) => tab,
        Err(reason) => return vec![echo(EchoLevel::Warn, reason)],
    };
    let listing = found_layouts(&tab);
    let (names, warning) = cycle(&listing.found);
    let mut effects: Vec<Effect> = warning.into_iter().collect();
    let mut from = current_layout(&tab);
    let mut skipped = Vec::new();
    for _ in 0..names.len() {
        let Some(next) = presets::step(&names, from.as_deref(), forward) else {
            break;
        };
        match apply_named(next, &tab, &listing, ApplyTarget::CurrentTab, true) {
            Ok(applied) => {
                // Named first, so a warning after it (the options, a skipped
                // file, or the host refusing the layout) is the message the
                // user is left with.
                effects.insert(0, echo(EchoLevel::Info, format!("layout: {next}")));
                effects.extend(skipped.into_iter().map(|s| echo(EchoLevel::Warn, s)));
                effects.extend(applied);
                return effects;
            }
            Err(reason) => {
                skipped.push(reason);
                from = Some(next.to_string());
            }
        }
    }
    effects.extend(skipped.into_iter().map(|s| echo(EchoLevel::Warn, s)));
    if names.is_empty() {
        effects.push(echo(
            EchoLevel::Warn,
            "layout: layout.cycle names no layout to cycle through",
        ));
    }
    effects
}

fn size_to_wit(size: Size) -> WitSize {
    match size {
        Size::Fraction(f) => WitSize::Fraction(f),
        Size::Cells(c) => WitSize::Cells(c),
    }
}

/// Push `node` and its subtree as `apply-layout`'s flat nodes, root first,
/// each split naming its children by index, each pane's content from
/// `leaf`. Returns `node`'s index.
fn flatten<P>(
    node: &Node<P>,
    size: Option<Size>,
    out: &mut Vec<LayoutNode>,
    leaf: &mut dyn FnMut(&P) -> PaneContent,
) -> u32 {
    let at = out.len();
    out.push(LayoutNode {
        kind: LayoutNodeKind::Pane(LayoutPane {
            content: PaneContent::Existing(0),
            focus: false,
        }),
        size: None,
    });
    let kind = match node {
        Node::Pane { pane, focus } => LayoutNodeKind::Pane(LayoutPane {
            content: leaf(pane),
            focus: *focus,
        }),
        Node::Split { across, children } => {
            let children = children
                .iter()
                .map(|(size, child)| flatten(child, *size, out, leaf))
                .collect();
            LayoutNodeKind::Split(LayoutSplit {
                // `vertical` is a `<C-w>v` split: side by side.
                orientation: if *across {
                    SplitOrientation::Vertical
                } else {
                    SplitOrientation::Horizontal
                },
                children,
            })
        }
    };
    out[at] = LayoutNode {
        kind,
        size: size.map(size_to_wit),
    };
    at as u32
}

struct Component;

impl GrammarCallbacks for Component {
    fn parse_ex_args(callback: u32, rest: String, _bang: bool) -> Result<Args, String> {
        let rest = rest.trim();
        match callback {
            CB_PARSE_NAME => Ok(if rest.is_empty() {
                Args::None
            } else {
                Args::String(rest.to_string())
            }),
            CB_PARSE_NONE if rest.is_empty() => Ok(Args::None),
            CB_PARSE_NONE => Err("takes no arguments".to_string()),
            other => Err(format!("layout: unknown parse callback {other}")),
        }
    }

    fn apply_ex_command(
        callback: u32,
        ctx: ExCommandContext,
        doc: &Document,
        _tree: Option<&TreeSnapshot>,
    ) -> Result<Vec<Effect>, String> {
        if mode_is_off() {
            return Ok(vec![off_echo()]);
        }
        Ok(match callback {
            CB_LAYOUT | CB_LAYOUT_TAB => {
                let target = if callback == CB_LAYOUT {
                    ApplyTarget::CurrentTab
                } else {
                    ApplyTarget::NewTab
                };
                match &ctx.args {
                    Args::String(name) => apply(name, target),
                    _ => vec![open_layouts_picker(if callback == CB_LAYOUT {
                        picker::Use::Apply
                    } else {
                        picker::Use::NewTab
                    })],
                }
            }
            CB_NEXT => cycle_step(true),
            CB_RUN_PENDING => run_pending(doc),
            CB_SAVE | CB_SAVE_PROJECT => {
                let into = if callback == CB_SAVE {
                    SaveInto::User
                } else {
                    SaveInto::Project
                };
                match &ctx.args {
                    Args::String(name) => save_layout(name, ctx.bang, into),
                    _ => vec![echo(
                        EchoLevel::Warn,
                        "layout: name the layout to save it as (`:layout-save <name>`)",
                    )],
                }
            }
            CB_DELETE => match &ctx.args {
                Args::String(name) => delete_layout(name),
                _ => vec![open_layouts_picker(picker::Use::Delete)],
            },
            CB_DELETE_FILE => match &ctx.args {
                // Typed (`:layout-delete-file <path>`), or as the confirm
                // carries it.
                Args::String(path) => delete_file(path),
                Args::List(values) => match values.first() {
                    Some(ArgValue::String(path)) => delete_file(path),
                    _ => vec![echo(EchoLevel::Warn, "layout: no layout file named")],
                },
                _ => vec![echo(EchoLevel::Warn, "layout: no layout file named")],
            },
            CB_PREV => cycle_step(false),
            other => return Err(format!("layout: unknown ex-command callback {other}")),
        })
    }

    fn apply_operator(
        _callback: u32,
        _ctx: OperatorContext,
        _doc: &Document,
        _tree: Option<&TreeSnapshot>,
    ) -> Result<Vec<Effect>, String> {
        Err("layout contributes no operators".to_string())
    }

    fn apply_motion(
        _callback: u32,
        _ctx: MotionContext,
        _doc: &Document,
        _tree: Option<&TreeSnapshot>,
    ) -> Result<MotionResult, String> {
        Err("layout contributes no motions".to_string())
    }

    fn apply_text_object(
        _callback: u32,
        _ctx: TextObjectContext,
        _doc: &Document,
        _tree: Option<&TreeSnapshot>,
    ) -> Result<Range, String> {
        Err("layout contributes no text objects".to_string())
    }

    fn apply_action(
        _callback: u32,
        _ctx: ActionContext,
        _doc: &Document,
        _tree: Option<&TreeSnapshot>,
    ) -> Result<Vec<Effect>, String> {
        Err("layout contributes no actions".to_string())
    }
}

/// The `layouts` picker, for what accepting a row does.
fn open_layouts_picker(use_: picker::Use) -> Effect {
    Effect::OpenPicker(OpenPickerPayload {
        source: picker::SOURCE.to_string(),
        args: use_.arg().into_iter().map(str::to_string).collect(),
        root: None,
        fill_action: None,
        query: None,
    })
}

/// A command taking a layout's name, and `!` to replace one.
fn spec_bang(args_schema: Vec<ArgSpec>) -> ExCommandSpec {
    ExCommandSpec {
        accepts_bang: true,
        ..spec(args_schema)
    }
}

fn name_arg(doc: &str) -> ArgSpec {
    ArgSpec {
        name: "name".to_string(),
        kind: ArgKind::String,
        doc: doc.to_string(),
        prompt: "Layout: ".to_string(),
        default: ArgDefault::None,
        completion: None,
        picker: None,
    }
}

fn spec(args_schema: Vec<ArgSpec>) -> ExCommandSpec {
    ExCommandSpec {
        latency_class: LatencyClass::Reflex,
        accepts_bang: false,
        accepts_range: false,
        args_schema,
        surface_form: SurfaceForm::Keyword,
    }
}

impl PickerSource for Component {
    // @example picker-source.accept: Turn an accepted row back into the command it names
    fn accept(
        source: String,
        _ctx: PickerContext,
        routing: RoutingPayload,
    ) -> Result<PickerAcceptOutcome, String> {
        if source != picker::SOURCE {
            return Err(format!("layout: no picker source `{source}`"));
        }
        picker::accept(routing)
    }
    // @end-example

    /// Every layout the active tab can name. The files are read here, once
    /// per open, for their descriptions; one that does not read is listed
    /// with why, so a broken file is found rather than missed.
    fn init(
        source: String,
        _ctx: PickerContext,
        args: Vec<String>,
    ) -> Result<Vec<CandidatePair>, String> {
        if source != picker::SOURCE {
            return Err(format!("layout: no picker source `{source}`"));
        }
        if mode_is_off() {
            return Err(
                "layout: layout-mode is off (`:set layout.enabled=true` turns it on)".to_string(),
            );
        }
        let listing = found_layouts(&active_tab()?);
        let files: Vec<picker::FileRow> = listing
            .found
            .iter()
            .map(|found| picker::FileRow {
                name: found.name.clone(),
                project: found.origin == Origin::Project,
                about: host_services::read_file(&found.path)
                    .and_then(|text| files::parse(&text))
                    .map(|layout| layout.description),
            })
            .collect();
        let use_ = picker::Use::from_args(&args);
        let rows = picker::rows(&files, use_, &listing.unread);
        if use_ != picker::Use::Apply && files.is_empty() {
            return Err(format!(
                "layout: no layout files {} (write one as \
                 <config>/layouts/<name>.toml or .lattice/layouts/<name>.toml){}",
                use_.empty_reason(),
                listing
                    .unread
                    .iter()
                    .map(|err| format!("; {err}"))
                    .collect::<String>()
            ));
        }
        Ok(rows
            .into_iter()
            .map(|(candidate, routing)| CandidatePair { candidate, routing })
            .collect())
    }
}

impl Guest for Component {
    fn register_grammar() {
        grammar::register_completion_values(
            PRESET_NAMES,
            &Preset::ALL
                .iter()
                .map(|p| p.name().to_string())
                .collect::<Vec<_>>(),
        );
        grammar::register_ex_command(
            "layout",
            "Arrange this tab as the named layout: a preset (even-horizontal, even-vertical, \
             main-left, main-top, grid), which keeps every pane, or a layout file.",
            &spec(vec![ArgSpec {
                name: "name".to_string(),
                kind: ArgKind::String,
                doc: "the layout to arrange the tab's panes as".to_string(),
                prompt: "Layout: ".to_string(),
                default: ArgDefault::None,
                completion: Some(PRESET_NAMES.to_string()),
                // Not the `layouts` picker: an argument's picker fills the
                // `:` line with a value, and that one runs the layout.
                picker: None,
            }]),
            CB_PARSE_NAME,
            CB_LAYOUT,
        );
        grammar::register_ex_command(
            "layout-tab",
            "Open the named layout file in new tabs, after this one.",
            &spec(vec![ArgSpec {
                name: "name".to_string(),
                kind: ArgKind::String,
                doc: "the layout file to open".to_string(),
                prompt: "Layout: ".to_string(),
                default: ArgDefault::None,
                completion: None,
                picker: None,
            }]),
            CB_PARSE_NAME,
            CB_LAYOUT_TAB,
        );
        grammar::register_ex_command(
            "layout-save",
            "Save this tab's panes as a layout file of your own, `<name>.toml` in \
             `<config>/layouts`: each pane's file (relative to the project), named \
             buffer, or nothing. `!` replaces one already saved.",
            &spec_bang(vec![name_arg("the name to save the layout as")]),
            CB_PARSE_NAME,
            CB_SAVE,
        );
        grammar::register_ex_command(
            "layout-save-project",
            "Save this tab's panes as a layout file of this project's, `<name>.toml` in \
             `.lattice/layouts`. `!` replaces one already saved.",
            &spec_bang(vec![name_arg("the name to save the layout as")]),
            CB_PARSE_NAME,
            CB_SAVE_PROJECT,
        );
        grammar::register_ex_command(
            "layout-delete",
            "Delete the named layout file, the one `:layout <name>` would use, after \
             asking. Bare, it opens a picker over the layout files.",
            &spec(vec![name_arg("the layout file to delete")]),
            CB_PARSE_NAME,
            CB_DELETE,
        );
        grammar::register_ex_command(
            DELETE_FILE,
            "Delete a layout file by its path: what `:layout-delete`'s confirm runs. \
             Only a layout file the tab can see is deleted.",
            &spec(vec![ArgSpec {
                name: "path".to_string(),
                kind: ArgKind::String,
                doc: "the layout file's path".to_string(),
                prompt: "Path: ".to_string(),
                default: ArgDefault::None,
                completion: None,
                picker: None,
            }]),
            CB_PARSE_NAME,
            CB_DELETE_FILE,
        );
        grammar::register_ex_command(
            "layout-run-pending",
            "Run the command a project layout's pane is holding, in that pane. `<CR>` in \
             the pane does the same.",
            &spec(Vec::new()),
            CB_PARSE_NONE,
            CB_RUN_PENDING,
        );
        grammar::register_ex_command(
            "layout-next",
            "Arrange this tab's panes as the next layout in `layout.cycle`, wrapping.",
            &spec(Vec::new()),
            CB_PARSE_NONE,
            CB_NEXT,
        );
        grammar::register_ex_command(
            "layout-prev",
            "Arrange this tab's panes as the previous layout in `layout.cycle`, wrapping.",
            &spec(Vec::new()),
            CB_PARSE_NONE,
            CB_PREV,
        );
    }

    /// `layout-mode` owns the key, at its own minor-mode layer. `universal`,
    /// not `global`: the panes are arranged from whichever buffer has focus,
    /// a file tree or a help page as much as a document.
    fn register_modes() {
        modes::register_mode(&ModeDeclaration {
            id: MODE_ID.to_string(),
            kind: ModeKind::Minor,
            activation_policy: ActivationPolicy::Universal,
            capabilities: ModeCapabilities::empty(),
            target_language: None,
            options: Vec::new(),
            // tmux's `prefix Space`, under vim's window prefix.
            keymap: vec![ModeKeymapBinding {
                binding_mode: BindingMode::Normal,
                chord: "<C-w><Space>".to_string(),
                command: "layout-next".to_string(),
            }],
            form: None,
            refresh_action: None,
            fold_toggle_action: None,
            implies: vec![],
        });
        // A held pane's buffer: read-only through `read-only-mode`, and
        // `<CR>` runs what it holds. Manual: only a held pane is made in it.
        modes::register_mode(&ModeDeclaration {
            id: PENDING_MODE.to_string(),
            kind: ModeKind::Major,
            activation_policy: ActivationPolicy::Manual,
            capabilities: ModeCapabilities::empty(),
            target_language: None,
            options: Vec::new(),
            keymap: vec![ModeKeymapBinding {
                binding_mode: BindingMode::Normal,
                chord: "<CR>".to_string(),
                command: "layout-run-pending".to_string(),
            }],
            form: None,
            refresh_action: None,
            fold_toggle_action: None,
            implies: vec!["read-only-mode".to_string()],
        });
    }

    fn register_options() {
        config::register_option(
            MAIN_SIZE,
            OptionType::String,
            MAIN_SIZE_DEFAULT,
            "the main pane's share in the `main-left` and `main-top` layouts: a percentage \
             (`60%`) or a number of cells (`80`)",
        );
        // A list of names, not an enum: saved layouts join the presets here.
        let names = default_cycle();
        let mut nodes = vec![ValueNode::List(
            (1..=names.len() as u32).collect::<Vec<_>>(),
        )];
        nodes.extend(names.into_iter().map(ValueNode::String));
        let _ = config::register_structured_option(
            CYCLE,
            &ConfigSchema {
                nodes: vec![
                    SchemaNode::ListOf(1),
                    SchemaNode::Scalar(OptionType::String),
                ],
                root: 0,
            },
            &ConfigValue { nodes, root: 0 },
            "the layouts `:layout-next` and `<C-w><Space>` step through, in order",
        );
    }

    fn register_picker_sources() {
        lattice::plugin_host::picker_registry::register_picker_source(&picker::spec());
    }

    fn register_events() {
        let deferred = EventFilter {
            kinds: Some(vec![EventKind::Deferred]),
            path_globs: None,
            major_modes: None,
            minor_modes: None,
        };
        lattice::plugin_host::events::subscribe(&deferred, ON_DEFERRED);
    }

    fn on_event(handler: u32, ev: Event) {
        let Event::Deferred(payload) = ev else {
            return;
        };
        if handler != ON_DEFERRED {
            return;
        }
        let effects = match Job::decode(&payload) {
            Some(job) => run_job(job),
            None => vec![echo(
                EchoLevel::Warn,
                "layout: a deferred save or delete did not read back; nothing was done",
            )],
        };
        if let Err(reason) = host_services::post_effects(&effects) {
            eprintln!("layout: {reason}");
        }
    }

    fn on_wake(_id: u32) {}

    fn register_help_topics() {
        let _ = help::register_topic(
            "",
            "Arrange a tab's panes: presets, and cycling through them with `<C-w><Space>`.",
            include_str!("../doc/layout.md"),
            &["layout".to_string()],
        );
    }
}

export!(Component with_types_in bindings);

#[cfg(test)]
mod tests {
    use super::*;

    fn named(names: &[&str], dir: &str) -> Vec<(String, String)> {
        names
            .iter()
            .map(|n| (n.to_string(), format!("{dir}/{n}.toml")))
            .collect()
    }

    /// The project's file wins a name it shares with the user's; each
    /// resolves files against its own base.
    #[test]
    fn a_projects_file_wins_a_name_the_users_has() {
        let found = merge(
            named(&["dev", "notes"], "/cfg/layouts"),
            Some(("/p".to_string(), named(&["dev"], "/p/.lattice/layouts"))),
            "/here",
        );
        let by = |name: &str| found.iter().find(|f| f.name == name).unwrap();
        assert_eq!(found.len(), 2);
        assert_eq!(by("dev").origin, Origin::Project);
        assert_eq!(by("dev").path, "/p/.lattice/layouts/dev.toml");
        assert_eq!(by("dev").base, "/p");
        assert_eq!(by("notes").origin, Origin::User);
        assert_eq!(by("notes").base, "/here");
    }

    fn found(origin: Origin) -> Found {
        Found {
            name: "dev".to_string(),
            path: "/x/dev.toml".to_string(),
            origin,
            base: "/p".to_string(),
        }
    }

    const PANES: &str = r#"
[root]
split = "vertical"
children = [
    { command = "terminal cargo test" },
    { file = "src/a.rs" },
    { buffer = "*compilation*" },
]
"#;

    fn contents(tabs: &[LayoutTab]) -> Vec<PaneContent> {
        tabs[0]
            .nodes
            .iter()
            .filter_map(|n| match &n.kind {
                LayoutNodeKind::Pane(p) => Some(p.content.clone()),
                LayoutNodeKind::Split(_) => None,
            })
            .collect()
    }

    /// The user's own layout runs its commands.
    #[test]
    fn a_users_layout_runs_its_commands() {
        let layout = files::parse(PANES).unwrap();
        let (tabs, held) = lower(&layout, &found(Origin::User), None);
        assert!(held.is_empty());
        assert!(matches!(
            contents(&tabs).as_slice(),
            [
                PaneContent::Command(c),
                PaneContent::File(f),
                PaneContent::Buffer(BufferRef::Name(b)),
            ] if c == "terminal cargo test" && f == "/p/src/a.rs" && b == "*compilation*"
        ));
    }

    /// A project's layout holds its commands back, and says which.
    #[test]
    fn a_projects_layout_holds_its_commands_back() {
        let layout = files::parse(PANES).unwrap();
        let (tabs, held) = lower(&layout, &found(Origin::Project), None);
        assert_eq!(held, vec!["terminal cargo test".to_string()]);
        assert!(matches!(
            contents(&tabs).as_slice(),
            [
                PaneContent::Synthetic(held),
                PaneContent::File(_),
                PaneContent::Buffer(_)
            ] if held.mode_id == PENDING_MODE
                && held.name == "*layout: terminal cargo test*"
                && held.content.as_deref().is_some_and(|t| t.contains("    terminal cargo test\n"))
        ));
    }

    /// `<CR>`'s tree is the snapshot's, the held pane now a command with
    /// focus and every other pane kept.
    #[test]
    fn running_a_held_pane_keeps_every_other_pane() {
        let leaf = |id: u32, focus: bool| LayoutNode {
            size: None,
            kind: LayoutNodeKind::Pane(LayoutPane {
                content: PaneContent::Existing(id),
                focus,
            }),
        };
        let nodes = vec![
            LayoutNode {
                size: None,
                kind: LayoutNodeKind::Split(LayoutSplit {
                    orientation: SplitOrientation::Vertical,
                    children: vec![1, 2],
                }),
            },
            leaf(7, false),
            leaf(9, true),
        ];
        let out = with_command(&nodes, 7, "Tree").unwrap();
        assert!(matches!(&out[1].kind, LayoutNodeKind::Pane(p)
            if p.focus && matches!(&p.content, PaneContent::Command(c) if c == "Tree")));
        assert!(matches!(&out[2].kind, LayoutNodeKind::Pane(p)
            if !p.focus && matches!(p.content, PaneContent::Existing(9))));
        assert!(with_command(&nodes, 8, "Tree").is_none());
    }

    /// A held command is its words, and its pane shows all of them: a run
    /// of spaces collapses, and a long command wraps rather than running
    /// out of sight.
    #[test]
    fn a_held_command_shows_every_word_it_runs() {
        assert_eq!(
            held_line("terminal   env      sh -c x"),
            "terminal env sh -c x"
        );
        let long = format!("terminal {}", vec!["word"; 30].join(" "));
        let text = held_text(&long);
        let shown: Vec<&str> = text.lines().filter(|l| l.starts_with("    ")).collect();
        assert!(shown.len() > 1, "{text}");
        assert!(
            shown.iter().all(|l| l.chars().count() <= HELD_WIDTH + 4),
            "{text}"
        );
        let words: Vec<&str> = shown.iter().flat_map(|l| l.split_whitespace()).collect();
        assert_eq!(words.join(" "), long);
    }
}
