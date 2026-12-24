//! `layout`: arrange a tab's panes.
//!
//! Presets re-tile the panes a tab already has (`:layout main-left`), and
//! `:layout-next` / `<C-w><Space>` cycle through them. Everything hangs off
//! `layout-mode`, so `:set layout.enabled=false` and `:plugin-unload layout`
//! each take the whole surface with them.
//!
//! The plugin reads the tab from `layout.snapshot` and hands back an
//! `apply-layout` naming the same panes in a new shape; the host owns the
//! pane tree and applies it. Design: `docs/dev/architecture/layout.md`.

// The manifest is embedded in the component, so there is no `plugin.toml`.
// No capabilities: the plugin reads the editor's own panes and returns a
// layout, which the host checks on its own; it touches no file.
lattice_plugin_sdk::manifest!(
    r#"
id = "layout"
provides = ["grammar", "modes", "config", "help"]
default_modes = ["layout-mode"]
"#
);

wit_bindgen::generate!({
    world: "layout-plugin",
    path: "../../crates/lattice-wit/wit",
});

use std::cell::RefCell;
use std::collections::HashMap;

use exports::lattice::plugin_host::grammar_callbacks::Guest as GrammarCallbacks;
use lattice::plugin_host::buffer::Document;
use lattice::plugin_host::config::{ConfigSchema, ConfigValue, OptionType, SchemaNode, ValueNode};
use lattice::plugin_host::layout::{self as host_layout, TabSnapshot};
use lattice::plugin_host::modes::{
    ActivationPolicy, BindingMode, ModeCapabilities, ModeDeclaration, ModeKeymapBinding, ModeKind,
};
use lattice::plugin_host::tree_sitter::TreeSnapshot;
use lattice::plugin_host::types::{
    ActionContext, ApplyLayoutPayload, ApplyTarget, ArgDefault, ArgKind, ArgSpec, Args, EchoLevel,
    EchoPayload, Effect, ExCommandContext, ExCommandSpec, LatencyClass, LayoutNode, LayoutNodeKind,
    LayoutPane, LayoutSplit, LayoutTab, MotionContext, MotionResult, OperatorContext, PaneContent,
    Range, Size as WitSize, SplitOrientation, SurfaceForm, TabVersion, TextObjectContext,
};
use lattice::plugin_host::{config, grammar, help, modes};

mod presets;

use presets::{Given, Node, Preset, Size};

const MODE_ID: &str = "layout-mode";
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

thread_local! {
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

/// `layout.cycle`'s names that name a preset, and a warning naming the rest.
fn cycle() -> (Vec<String>, Option<Effect>) {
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
    let (known, unknown): (Vec<String>, Vec<String>) =
        names.into_iter().partition(|n| Preset::named(n).is_some());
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

/// Every preset's name, for messages.
fn preset_list() -> String {
    Preset::ALL
        .iter()
        .map(|p| p.name())
        .collect::<Vec<_>>()
        .join(", ")
}

/// Re-tile the active tab as `name`, and remember it as the tab's.
fn apply(name: &str) -> Vec<Effect> {
    let Some(preset) = Preset::named(name) else {
        return vec![echo(
            EchoLevel::Warn,
            format!(
                "layout: no layout called `{name}` (presets: {})",
                preset_list()
            ),
        )];
    };
    let tab = match active_tab() {
        Ok(tab) => tab,
        Err(reason) => return vec![echo(EchoLevel::Warn, reason)],
    };
    let (main, warning) = main_size();
    let ids: Vec<u32> = tab.panes.iter().map(|p| p.id).collect();
    if ids.is_empty() {
        return vec![echo(EchoLevel::Warn, "layout: this tab has no panes")];
    }
    let active = tab.panes.iter().position(|p| p.active).unwrap_or(0);
    let mut nodes = Vec::new();
    flatten(&preset.arrange(&ids, active, main), None, &mut nodes);
    let given = Given {
        name: name.to_string(),
        over: tab.shape,
        before: current_layout(&tab),
    };
    LAST.with(|last| last.borrow_mut().insert(tab.id, given));
    let mut effects: Vec<Effect> = warning.into_iter().collect();
    effects.push(Effect::ApplyLayout(ApplyLayoutPayload {
        tabs: vec![LayoutTab {
            // Kept: re-tiling a tab is not renaming it.
            label: tab.label,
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
    effects
}

/// Step the active tab through `layout.cycle`, naming where it landed.
fn cycle_step(forward: bool) -> Vec<Effect> {
    let (names, warning) = cycle();
    let tab = match active_tab() {
        Ok(tab) => tab,
        Err(reason) => return vec![echo(EchoLevel::Warn, reason)],
    };
    let last = current_layout(&tab);
    let Some(next) = presets::step(&names, last.as_deref(), forward).map(str::to_string) else {
        let mut effects: Vec<Effect> = warning.into_iter().collect();
        effects.push(echo(
            EchoLevel::Warn,
            "layout: layout.cycle names no layout to cycle through",
        ));
        return effects;
    };
    // Named first, so a warning after it (the options, or the host
    // refusing the layout) is the message the user is left with.
    let mut effects = vec![echo(EchoLevel::Info, format!("layout: {next}"))];
    effects.extend(warning);
    effects.extend(apply(&next));
    effects
}

fn size_to_wit(size: Size) -> WitSize {
    match size {
        Size::Fraction(f) => WitSize::Fraction(f),
        Size::Cells(c) => WitSize::Cells(c),
    }
}

/// Push `node` and its subtree as `apply-layout`'s flat nodes, root first,
/// each split naming its children by index. Returns `node`'s index.
fn flatten(node: &Node, size: Option<Size>, out: &mut Vec<LayoutNode>) -> u32 {
    let at = out.len();
    out.push(LayoutNode {
        kind: LayoutNodeKind::Pane(LayoutPane {
            content: PaneContent::Existing(0),
            focus: false,
        }),
        size: None,
    });
    let kind = match node {
        Node::Pane { id, focus } => LayoutNodeKind::Pane(LayoutPane {
            content: PaneContent::Existing(*id),
            focus: *focus,
        }),
        Node::Split { across, children } => {
            let children = children
                .iter()
                .map(|(size, child)| flatten(child, *size, out))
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
        _doc: &Document,
        _tree: Option<&TreeSnapshot>,
    ) -> Result<Vec<Effect>, String> {
        if mode_is_off() {
            return Ok(vec![off_echo()]);
        }
        Ok(match callback {
            CB_LAYOUT => match &ctx.args {
                Args::String(name) => apply(name),
                _ => vec![echo(
                    EchoLevel::Info,
                    format!("layout: name a layout (presets: {})", preset_list()),
                )],
            },
            CB_NEXT => cycle_step(true),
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

fn spec(args_schema: Vec<ArgSpec>) -> ExCommandSpec {
    ExCommandSpec {
        latency_class: LatencyClass::Reflex,
        accepts_bang: false,
        accepts_range: false,
        args_schema,
        surface_form: SurfaceForm::Keyword,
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
            "Arrange this tab's panes as the named layout: even-horizontal, even-vertical, \
             main-left, main-top or grid. Every pane keeps its buffer, cursor and scroll.",
            &spec(vec![ArgSpec {
                name: "name".to_string(),
                kind: ArgKind::String,
                doc: "the layout to arrange the tab's panes as".to_string(),
                prompt: "Layout: ".to_string(),
                default: ArgDefault::None,
                completion: Some(PRESET_NAMES.to_string()),
                picker: None,
            }]),
            CB_PARSE_NAME,
            CB_LAYOUT,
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

    fn register_help_topics() {
        let _ = help::register_topic(
            "",
            "Arrange a tab's panes: presets, and cycling through them with `<C-w><Space>`.",
            include_str!("../doc/layout.md"),
            &["layout".to_string()],
        );
    }
}

export!(Component);
