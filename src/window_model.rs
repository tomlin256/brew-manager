// =============================================================================
// brew-manager — macOS menu bar status for outdated Homebrew packages
//
// Copyright (c) 2026 Rob Tomlin
//
// Licensed under the MIT License. See LICENSE file in the project root for
// full license information.
// =============================================================================

//! The packages window as data: its two tabs, Upgrade's tree of outdated
//! packages with their relations and tick boxes, and Install's search and
//! the packages it found; the phases from ticking to a run's end; every text
//! and button the window shows; and what a quit does while a run goes on,
//! whether Quit was chosen in the app or AppKit asks before it ends the app.
//! `src/app/window.rs` draws it and sends the worker what it asks for.

use crate::alerts::NAMES_SHOWN;
use crate::brew::{Kind, Package};
use crate::config::Rules;
use crate::menu_model::version_shown;
use crate::relations::{Key, Relations};
use crate::request::{Ended, Plan, Ran, Request, Verb};
use crate::search::{Available, Listed, Query, Results, Search};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

/// The most lines of a run's output the window keeps: the last ones.
pub const OUTPUT_LINES: usize = 10_000;

/// What the question about Quit says under it.
pub const QUIT_INFORMATIVE: &str =
    "Homebrew stops as it does on Control-C in Terminal, and Brew Manager quits once it has.";

/// The button that answers yes to the question about Quit.
pub const QUIT_YES: &str = "Stop and Quit";

/// A tab of the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    /// The outdated packages of the last good check, to upgrade.
    Upgrade,
    /// The packages a search found, to install.
    Install,
}

impl Tab {
    /// What the tab's ticks ask Homebrew to do.
    pub fn verb(self) -> Verb {
        match self {
            Self::Upgrade => Verb::Upgrade,
            Self::Install => Verb::Install,
        }
    }

    /// The window's title while the tab shows.
    pub fn title(self) -> &'static str {
        match self {
            Self::Upgrade => "Upgrade Homebrew Packages",
            Self::Install => "Install Homebrew Packages",
        }
    }

    /// The tab's name on the control that chooses it.
    pub fn label(self) -> &'static str {
        match self {
            Self::Upgrade => "Upgrade",
            Self::Install => "Install",
        }
    }
}

/// What Stop and Quit does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Quit {
    /// Quit now: no upgrade or install runs.
    Now,
    /// Quit once the upgrade or install has ended; `stop` says whether the
    /// worker is still to be told to stop it, as [`Window::stop`] says.
    AfterRun { stop: bool },
}

/// What a quit is to do, whether Quit was chosen in the app or AppKit asks
/// before it ends the app, as on a logout, a restart or Quit in Activity
/// Monitor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QuitAsked {
    /// Quit now: no upgrade or install runs.
    Now,
    /// Ask this question first: "Stop the upgrade and quit?" or "Stop the
    /// install and quit?".
    Ask(String),
    /// Wait: the question shows already, or Stop and Quit was chosen, and
    /// the app quits once the run has ended.
    Wait,
}

/// A row of the Upgrade tab's tree.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Node {
    /// "Formulae (73)" or "Casks (3)": the packages of one kind.
    Group(Kind),
    /// A package, and which of its relations it expands to.
    Package(Key, Offers),
    /// "Needs (n)" under a package: the outdated packages it depends on.
    Needs(Key),
    /// "Used by (n)" under a package: the outdated packages that depend on
    /// it.
    UsedBy(Key),
    /// "Dependencies unknown: …" under a package, when `brew info` failed.
    Unknown(Key),
}

/// Which relations a package's row expands to: both under its group; only
/// Needs under Needs, and only Used by under Used by, so the tree ends, as
/// dependencies have no cycles.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Offers {
    Both,
    Needs,
    UsedBy,
}

/// What a row of the Upgrade tab's tree shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub title: String,
    /// The installed version, a cask's cut at its first comma; empty but for
    /// a package.
    pub installed: String,
    /// The version brew would upgrade to, cut the same way.
    pub available: String,
    pub tick: Tick,
}

/// A row's tick box.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tick {
    /// No tick box: a group, a section or a note; or a package found that
    /// is installed or disabled, as its title says.
    None,
    /// No tick box, as brew does not upgrade a pinned package; the title
    /// says "(pinned)".
    Pinned,
    /// A tick box, ticked or not.
    Box(bool),
}

/// A row of the Install tab's list.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Found {
    /// "Formulae (6)" or "Casks (16)": what the search found of one kind,
    /// with the count of all it found.
    Group(Kind),
    /// A package found.
    Package(Key),
    /// "3,491 more not shown: a longer text narrows the search", at the end
    /// of a group that found more than it lists.
    More(Kind),
}

/// What a row of the Install tab's list shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundRow {
    /// The name, then "(installed)", "(disabled)" or "(deprecated)", the
    /// first that holds.
    pub title: String,
    /// A package's version, a cask's cut at its first comma; empty but for
    /// a package.
    pub version: String,
    /// A package's description; empty but for a package.
    pub description: String,
    /// A tick box for a package that can be installed: one neither
    /// installed nor disabled.
    pub tick: Tick,
}

/// Where the window is, from ticking to a run's end.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Phase {
    /// The tab's list takes ticks. `notice` says why the last plan failed,
    /// if it did.
    Browsing { notice: Option<String> },
    /// The worker is asking Homebrew what running `request` would do.
    Planning(Request),
    /// The chicken box shows what Homebrew would do: brew's own text.
    Confirming { request: Request, plan: String },
    /// The request's upgrade or install runs, its output showing;
    /// `stopping` once Stop was chosen.
    Running { request: Request, stopping: bool },
    /// The run ended, its output still showing.
    Finished(Ran),
}

/// A button along the window's foot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    SelectAll,
    SelectNone,
    /// "Upgrade…": asks Homebrew what upgrading the Upgrade tab's ticks
    /// would do, for the chicken box.
    Upgrade,
    /// "Install…": asks Homebrew what installing the Install tab's ticks
    /// would do, for the chicken box.
    Install,
    Stop,
    Done,
}

impl Button {
    /// The text on the button.
    pub fn title(self) -> &'static str {
        match self {
            Self::SelectAll => "Select All",
            Self::SelectNone => "Select None",
            Self::Upgrade => "Upgrade…",
            Self::Install => "Install…",
            Self::Stop => "Stop",
            Self::Done => "Done",
        }
    }
}

/// What the window shows around the tab's list or the output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Controls {
    /// The text along the foot.
    pub status: String,
    pub spinner: bool,
    /// Whether the tab's list shows; otherwise the run's output does.
    pub list: bool,
    /// Whether the tick boxes take clicks.
    pub ticks: bool,
    /// Whether the tabs can be switched, and the Install tab's search field
    /// takes text.
    pub tabs: bool,
    /// The buttons shown, in order, each with whether it takes clicks.
    pub buttons: Vec<(Button, bool)>,
}

/// The chicken box.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Confirmation {
    pub message: String,
    pub informative: String,
    /// What Homebrew said it would do, as brew printed it, or, when it
    /// printed nothing, "Homebrew listed nothing to upgrade." (or install).
    pub plan: String,
    /// The button that answers yes: "Upgrade" or "Install".
    pub yes: String,
}

/// The window's state.
#[derive(Debug, Clone)]
pub struct Window {
    /// The tab showing.
    tab: Tab,
    /// The outdated packages of the last good check, by kind, then name.
    packages: BTreeMap<Key, Package>,
    pub(crate) rules: Rules,
    pub(crate) show_all: bool,
    attempted: BTreeMap<Key, String>,
    automatic_run: bool,
    relations: Result<Relations, String>,
    /// The Upgrade tab's ticks: always packages in `packages`, never pinned.
    ticked: BTreeSet<Key>,
    /// The Install tab's search, its list and its ticks.
    finder: Finder,
    phase: Phase,
    /// The last [`OUTPUT_LINES`] lines of the running or last run.
    output: VecDeque<String>,
    /// Whether the app quits once the run has ended: Stop and Quit was
    /// chosen during it, or it ended while the question about Quit showed.
    quitting: bool,
    /// Whether the question about Quit shows, unanswered.
    asking: bool,
    /// Whether AppKit waits for the app's answer to whether it may end the
    /// app.
    replying: bool,
}

/// The Install tab's search, its list and its ticks.
#[derive(Debug, Clone, Default)]
struct Finder {
    /// The text last searched for: none before a search, and after a blank
    /// text.
    query: Option<Query>,
    /// Whether the search for `query` runs.
    searching: bool,
    /// The list: what the search last answered found; empty before an
    /// answer, after a blank text, and after a failure.
    results: Results,
    /// Why the search last answered failed, if it did.
    failure: Option<String>,
    /// The Install tab's ticks: always packages in `results` that can be
    /// installed.
    ticked: BTreeSet<Key>,
}

impl Finder {
    /// What the list holds of `kind`.
    fn listed(&self, kind: Kind) -> &Listed {
        match kind {
            Kind::Formula => &self.results.formulae,
            Kind::Cask => &self.results.casks,
        }
    }

    /// The package found that `key` names, if the list holds it.
    fn available(&self, key: &Key) -> Option<&Available> {
        self.listed(key.kind)
            .packages
            .iter()
            .find(|package| package.name == key.name)
    }

    /// Whether `key` can be ticked: the list holds it, and it can be
    /// installed.
    fn tickable(&self, key: &Key) -> bool {
        self.available(key).is_some_and(installable)
    }
}

impl Default for Window {
    fn default() -> Self {
        Self {
            tab: Tab::Upgrade,
            packages: BTreeMap::new(),
            rules: Rules::default(),
            show_all: false,
            attempted: BTreeMap::new(),
            automatic_run: false,
            relations: Ok(Relations::default()),
            ticked: BTreeSet::new(),
            finder: Finder::default(),
            phase: Phase::Browsing { notice: None },
            output: VecDeque::new(),
            quitting: false,
            asking: false,
            replying: false,
        }
    }
}

impl Window {
    /// The tab showing.
    pub fn tab(&self) -> Tab {
        self.tab
    }

    /// Upgrade… or Install… in the menu, or a tab chosen: the window shows
    /// `tab`. It switches only while browsing, so the request asked about or
    /// running stays in view; a switch clears the reason a plan failed.
    pub fn open(&mut self, tab: Tab) {
        if self.browsing() && self.tab != tab {
            self.tab = tab;
            self.phase = Phase::Browsing { notice: None };
        }
    }

    /// A new check's list: it replaces the Upgrade tab's tree. That tab's
    /// ticks stay on packages still outdated and not pinned.
    pub fn set_list(&mut self, packages: &[Package], relations: &Result<Relations, String>) {
        self.packages = packages
            .iter()
            .map(|package| (Key::of(package), package.clone()))
            .collect();
        self.relations = relations.clone();
        self.attempted.retain(|key, version| {
            self.rules.automatic.contains(key)
                && self
                    .packages
                    .get(key)
                    .is_some_and(|p| &p.current_version == version)
        });
        self.ticked = self
            .ticked
            .iter()
            .filter(|key| self.manual_upgrade(key))
            .cloned()
            .collect();
    }

    pub(crate) fn set_rules(&mut self, rules: Rules) {
        self.ticked.retain(|key| rules.visible(key));
        self.rules = rules;
    }

    /// The tree's top rows: a group for each kind that has packages.
    pub fn roots(&self) -> Vec<Node> {
        [Kind::Formula, Kind::Cask]
            .into_iter()
            .filter(|kind| self.of_kind(*kind).next().is_some())
            .map(Node::Group)
            .collect()
    }

    /// The rows under `node`: none for a row that does not expand.
    pub fn children(&self, node: &Node) -> Vec<Node> {
        match node {
            Node::Group(kind) => self
                .of_kind(*kind)
                .map(|key| Node::Package(key.clone(), Offers::Both))
                .collect(),
            Node::Package(key, offers) => {
                if !self.packages.contains_key(key) {
                    return Vec::new();
                }
                let relations = match &self.relations {
                    Ok(relations) => relations,
                    Err(_) if *offers == Offers::Both => return vec![Node::Unknown(key.clone())],
                    Err(_) => return Vec::new(),
                };
                let needs = matches!(offers, Offers::Both | Offers::Needs)
                    && relations.needs(key).iter().any(|k| self.rules.visible(k));
                let used_by = matches!(offers, Offers::Both | Offers::UsedBy)
                    && relations.used_by(key).iter().any(|k| self.rules.visible(k));
                [
                    needs.then(|| Node::Needs(key.clone())),
                    used_by.then(|| Node::UsedBy(key.clone())),
                ]
                .into_iter()
                .flatten()
                .collect()
            }
            Node::Needs(key) => self
                .related(key, Relations::needs)
                .map(|need| Node::Package(need.clone(), Offers::Needs))
                .collect(),
            Node::UsedBy(key) => self
                .related(key, Relations::used_by)
                .map(|user| Node::Package(user.clone(), Offers::UsedBy))
                .collect(),
            Node::Unknown(_) => Vec::new(),
        }
    }

    /// What `node`'s row shows.
    pub fn row(&self, node: &Node) -> Row {
        let titled = |title: String| Row {
            title,
            installed: String::new(),
            available: String::new(),
            tick: Tick::None,
        };
        match node {
            Node::Group(kind) => titled(format!(
                "{} ({})",
                plural(*kind),
                self.of_kind(*kind).count()
            )),
            Node::Package(key, _) => match self.packages.get(key) {
                Some(package) => Row {
                    title: if package.pinned {
                        format!("{} (pinned)", package.name)
                    } else {
                        package.name.clone()
                    },
                    installed: version_shown(package.kind, &package.installed_version).to_owned(),
                    available: version_shown(package.kind, &package.current_version).to_owned(),
                    tick: if package.pinned {
                        Tick::Pinned
                    } else {
                        Tick::Box(self.ticked.contains(key))
                    },
                },
                None => match self.current_version(key) {
                    Some(version) => Row {
                        installed: version_shown(key.kind, version).to_owned(),
                        ..titled(key.name.clone())
                    },
                    None => titled(format!("{} (saved)", key.name)),
                },
            },
            Node::Needs(key) => titled(format!(
                "Needs ({})",
                self.related(key, Relations::needs).count()
            )),
            Node::UsedBy(key) => titled(format!(
                "Used by ({})",
                self.related(key, Relations::used_by).count()
            )),
            Node::Unknown(_) => {
                let reason = self.relations.as_ref().err().map_or("", String::as_str);
                let first = reason.lines().next().unwrap_or_default();
                titled(format!("Dependencies unknown: {first}"))
            }
        }
    }

    /// Return in the search field with `text`, while browsing: the search
    /// to send the worker. A blank text sends nothing, and empties the
    /// Install tab's list and its ticks; the text of the search running
    /// sends nothing again. A blank text, and a search sent, clear the
    /// reason a plan failed.
    pub fn search(&mut self, text: &str) -> Option<Query> {
        if !self.browsing() {
            return None;
        }
        let Some(query) = Query::new(text) else {
            self.finder = Finder::default();
            self.phase = Phase::Browsing { notice: None };
            return None;
        };
        let finder = &mut self.finder;
        if finder.searching && finder.query.as_ref() == Some(&query) {
            return None;
        }
        finder.query = Some(query.clone());
        finder.searching = true;
        self.phase = Phase::Browsing { notice: None };
        Some(query)
    }

    /// The worker's answer to a search. If it is for the text last searched
    /// for, what it found replaces the Install tab's list, or, if it failed,
    /// the list empties; the tab's ticks stay only on packages the list
    /// holds that can be installed. An answer for an older text changes
    /// nothing.
    pub fn searched(&mut self, search: &Search) {
        let finder = &mut self.finder;
        if finder.query.as_ref() != Some(&search.query) {
            return;
        }
        finder.searching = false;
        (finder.results, finder.failure) = match &search.result {
            Ok(results) => (results.clone(), None),
            Err(reason) => (Results::default(), Some(reason.clone())),
        };
        let ticked = std::mem::take(&mut finder.ticked);
        finder.ticked = ticked
            .into_iter()
            .filter(|key| finder.tickable(key))
            .collect();
    }

    /// The Install tab's top rows: a group for each kind the search found.
    pub fn found_roots(&self) -> Vec<Found> {
        [Kind::Formula, Kind::Cask]
            .into_iter()
            .filter(|kind| self.finder.listed(*kind).count > 0)
            .map(Found::Group)
            .collect()
    }

    /// The rows under `found`: a group's packages in the order brew gave
    /// them, then, if it found more than it lists, the row that says how
    /// many more; none under the other rows.
    pub fn found_children(&self, found: &Found) -> Vec<Found> {
        let Found::Group(kind) = found else {
            return Vec::new();
        };
        let listed = self.finder.listed(*kind);
        let mut rows: Vec<Found> = listed
            .packages
            .iter()
            .map(|package| Found::Package(Key::new(*kind, &package.name)))
            .collect();
        if listed.count > listed.packages.len() {
            rows.push(Found::More(*kind));
        }
        rows
    }

    /// What `found`'s row shows.
    pub fn found_row(&self, found: &Found) -> FoundRow {
        let titled = |title: String| FoundRow {
            title,
            version: String::new(),
            description: String::new(),
            tick: Tick::None,
        };
        match found {
            Found::Group(kind) => titled(format!(
                "{} ({})",
                plural(*kind),
                thousands(self.finder.listed(*kind).count)
            )),
            Found::Package(key) => match self.finder.available(key) {
                Some(package) => FoundRow {
                    title: match state_of(package) {
                        Some(state) => format!("{} ({state})", package.name),
                        None => package.name.clone(),
                    },
                    version: version_shown(package.kind, &package.version).to_owned(),
                    description: package.description.clone(),
                    tick: if installable(package) {
                        Tick::Box(self.finder.ticked.contains(key))
                    } else {
                        Tick::None
                    },
                },
                None => titled(key.name.clone()),
            },
            Found::More(kind) => {
                let listed = self.finder.listed(*kind);
                let more = listed.count.saturating_sub(listed.packages.len());
                titled(format!(
                    "{} more not shown: a longer text narrows the search",
                    thousands(more)
                ))
            }
        }
    }

    /// Ticks or unticks `key` on the tab showing, everywhere it shows
    /// there. Does nothing outside browsing, or for a package the tab cannot
    /// tick: one not in its list, pinned, installed or disabled. Like every
    /// change of the ticks, it clears the reason a plan failed.
    pub fn set_ticked(&mut self, key: &Key, ticked: bool) {
        if !self.browsing() || !self.tickable(key) {
            return;
        }
        let ticks = self.ticks_mut();
        if ticked {
            ticks.insert(key.clone());
        } else {
            ticks.remove(key);
        }
        self.phase = Phase::Browsing { notice: None };
    }

    /// Ticks every package that is not pinned, while browsing the Upgrade
    /// tab. The Install tab has no Select All, as a search can find
    /// hundreds.
    pub fn select_all(&mut self) {
        if self.browsing() && self.tab == Tab::Upgrade {
            self.ticked = self
                .packages
                .keys()
                .filter(|key| self.manual_upgrade(key))
                .cloned()
                .collect();
            self.phase = Phase::Browsing { notice: None };
        }
    }

    /// Clears the ticks of the tab showing, while browsing.
    pub fn select_none(&mut self) {
        if self.browsing() {
            self.ticks_mut().clear();
            self.phase = Phase::Browsing { notice: None };
        }
    }

    /// The request the ticks of the tab showing make, if anything is ticked
    /// there.
    pub fn request(&self) -> Option<Request> {
        Request::new(self.tab.verb(), self.ticks().iter().cloned()).ok()
    }

    pub fn phase(&self) -> &Phase {
        &self.phase
    }

    /// Upgrade… or Install… was chosen: while browsing with something
    /// ticked on the tab showing, the window waits for the plan of the
    /// request it returns, which the worker is to be sent.
    pub fn ask(&mut self) -> Option<Request> {
        if !self.browsing() {
            return None;
        }
        let request = self.request()?;
        self.phase = Phase::Planning(request.clone());
        Some(request)
    }

    /// The worker's answer: the plan of the request asked about brings the
    /// chicken box, or, if it failed, browsing with the reason. Any other
    /// answer is too late and changes nothing.
    pub fn planned(&mut self, plan: &Plan) {
        let Phase::Planning(request) = &self.phase else {
            return;
        };
        if *request != plan.request {
            return;
        }
        self.phase = match &plan.result {
            Ok(texts) => Phase::Confirming {
                request: request.clone(),
                plan: texts.join("\n").trim_end().to_owned(),
            },
            Err(reason) => Phase::Browsing {
                notice: Some(reason.clone()),
            },
        };
    }

    /// The chicken box's texts, while it shows, by what the request does.
    pub fn confirmation(&self) -> Option<Confirmation> {
        let Phase::Confirming { request, plan } = &self.phase else {
            return None;
        };
        let verb = request.verb();
        let (message, yes, can_include) = match verb {
            Verb::Upgrade => (
                "Upgrade with Homebrew?",
                "Upgrade",
                "packages the ticked ones need and packages that use them. An upgrade cannot \
                 be undone.",
            ),
            Verb::Install => (
                "Install with Homebrew?",
                "Install",
                "packages the ticked ones need and upgrades of installed packages. Brew \
                 Manager does not uninstall: to remove a package, run brew uninstall in \
                 Terminal.",
            ),
        };
        Some(Confirmation {
            message: message.to_owned(),
            informative: format!(
                "You ticked {}. Homebrew would do what is listed below, which can include \
                 {can_include}",
                names(request)
            ),
            plan: if plan.is_empty() {
                format!("Homebrew listed nothing to {}.", verb.command())
            } else {
                plan.clone()
            },
            yes: yes.to_owned(),
        })
    }

    /// Upgrade or Install in the chicken box: the run of the request it
    /// returns, which the worker is to be sent, starts.
    pub fn confirm(&mut self) -> Option<Request> {
        let Phase::Confirming { request, .. } = &self.phase else {
            return None;
        };
        let request = request.clone();
        self.start(&request);
        Some(request)
    }

    /// A recheck after a failed or stopped run must not start it again.
    pub(crate) fn automatic(&mut self) -> Result<Option<Request>, String> {
        if !self.browsing() || self.quitting {
            return Ok(None);
        }
        let mut due = self
            .rules
            .automatic
            .iter()
            .filter(|key| self.upgradable(key) && !self.attempted.contains_key(*key))
            .cloned()
            .peekable();
        if due.peek().is_none() {
            return Ok(None);
        }
        let request = Request::new(Verb::Upgrade, due)?;
        for key in request.keys() {
            self.attempted
                .insert(key.clone(), self.packages[&key].current_version.clone());
        }
        self.automatic_run = true;
        self.start(&request);
        Ok(Some(request))
    }

    fn start(&mut self, request: &Request) {
        self.output.clear();
        self.phase = Phase::Running {
            request: request.clone(),
            stopping: false,
        };
    }

    /// Cancel in the chicken box: back to the tab's list, ticks as they
    /// were.
    pub fn cancel(&mut self) {
        if matches!(self.phase, Phase::Confirming { .. }) {
            self.phase = Phase::Browsing { notice: None };
        }
    }

    /// Stop was chosen: whether the worker is to be told, which it is once.
    pub fn stop(&mut self) -> bool {
        match &mut self.phase {
            Phase::Running { stopping, .. } if !*stopping => {
                *stopping = true;
                true
            }
            _ => false,
        }
    }

    /// A line of the run's output; returns whether the oldest line kept was
    /// dropped to make room for it.
    pub fn output_line(&mut self, line: &str) -> bool {
        let full = self.output.len() == OUTPUT_LINES;
        if full {
            self.output.pop_front();
        }
        self.output.push_back(line.to_owned());
        full
    }

    /// The output kept, oldest first.
    pub fn output(&self) -> impl Iterator<Item = &str> {
        self.output.iter().map(String::as_str)
    }

    /// The run ended. A question about Quit still showing goes, taken as Stop
    /// and Quit, so the app quits. After an install, unless the app quits,
    /// returns the Install tab's text to search for again, which the worker
    /// is to be sent, so the list shows what is now installed.
    pub fn ran(&mut self, ran: &Ran) -> Option<Query> {
        if !matches!(self.phase, Phase::Running { .. }) {
            return None;
        }
        if std::mem::take(&mut self.asking) {
            self.quitting = true;
        }
        self.phase = Phase::Finished(ran.clone());
        if std::mem::take(&mut self.automatic_run) {
            self.phase = Phase::Browsing {
                notice: ran
                    .runs
                    .iter()
                    .any(|(_, end)| *end != Ended::Finished)
                    .then(|| finish_text(ran)),
            };
        }
        if ran.request.verb() != Verb::Install || self.quitting {
            return None;
        }
        let query = self.finder.query.clone()?;
        self.finder.searching = true;
        Some(query)
    }

    /// Done after a run: back to the tab it came from. The Upgrade tab's
    /// ticks stay until the check after the run gives its list, and the
    /// Install tab's until the search after an install answers.
    pub fn done(&mut self) {
        if matches!(self.phase, Phase::Finished(_)) {
            self.phase = Phase::Browsing { notice: None };
        }
    }

    /// Whether Quit asks first: it does while an upgrade or install runs.
    fn quit_asks(&self) -> bool {
        matches!(self.phase, Phase::Running { .. })
    }

    /// What Quit asks first, while an upgrade or install runs: "Stop the
    /// upgrade and quit?" or "Stop the install and quit?".
    pub fn quit_question(&self) -> Option<String> {
        let Phase::Running { request, .. } = &self.phase else {
            return None;
        };
        Some(format!("Stop the {} and quit?", request.verb().command()))
    }

    /// Quit was chosen in the app: it quits now unless an upgrade or install
    /// runs. While one does, Quit asks first, unless the question shows
    /// already or Stop and Quit was chosen: then it waits for the run to end.
    pub fn quit(&mut self) -> QuitAsked {
        let Some(question) = self.quit_question() else {
            return QuitAsked::Now;
        };
        if self.asking || self.quitting {
            return QuitAsked::Wait;
        }
        self.asking = true;
        QuitAsked::Ask(question)
    }

    /// AppKit asks whether it may end the app, as on a logout, a restart or
    /// Quit in Activity Monitor: as for [`Self::quit`], and unless the app
    /// quits now, AppKit waits for the app's answer, which
    /// [`Self::cancel_quit`] or [`Self::take_reply`] gives.
    pub fn should_terminate(&mut self) -> QuitAsked {
        let asked = self.quit();
        if asked != QuitAsked::Now {
            self.replying = true;
        }
        asked
    }

    /// Cancel was chosen in the question about Quit: the run goes on, and
    /// the next quit asks again. Returns whether AppKit waits, to be
    /// answered no, once; with no question showing, nothing is answered.
    pub fn cancel_quit(&mut self) -> bool {
        if !std::mem::take(&mut self.asking) {
            return false;
        }
        std::mem::take(&mut self.replying)
    }

    /// Stop and Quit was chosen: the question goes, and the app quits now if
    /// no upgrade or install runs, and otherwise once it has ended.
    pub fn stop_and_quit(&mut self) -> Quit {
        self.asking = false;
        if !self.quit_asks() {
            return Quit::Now;
        }
        self.quitting = true;
        Quit::AfterRun { stop: self.stop() }
    }

    /// Whether the app quits once the run has ended: Stop and Quit was
    /// chosen during it, or it ended while the question about Quit showed.
    pub fn quitting(&self) -> bool {
        self.quitting
    }

    /// Whether AppKit waits for the app's answer, as the app quits: it is
    /// then answered yes, in place of the app quitting by itself, once.
    pub fn take_reply(&mut self) -> bool {
        std::mem::take(&mut self.replying)
    }

    /// What shows around the tab's list or the output.
    pub fn controls(&self) -> Controls {
        let ticked_text = format!("{} ticked", self.ticks().len());
        match &self.phase {
            Phase::Browsing { notice } => {
                let (status, spinner) = match (notice, self.search_status(), &self.relations) {
                    (Some(notice), _, _) => (notice.clone(), false),
                    (None, _, Err(error)) if self.tab == Tab::Upgrade && self.show_all => {
                        (format!("Cannot show all: {error}"), false)
                    }
                    (None, Some(status), _) => status,
                    (None, None, _) => (ticked_text, false),
                };
                Controls {
                    status,
                    spinner,
                    list: true,
                    ticks: true,
                    tabs: true,
                    buttons: self.foot(true),
                }
            }
            Phase::Planning(request) => Controls {
                status: format!(
                    "Asking Homebrew what it would {}…",
                    request.verb().command()
                ),
                spinner: true,
                list: true,
                ticks: false,
                tabs: false,
                buttons: self.foot(false),
            },
            Phase::Confirming { .. } => Controls {
                status: ticked_text,
                spinner: false,
                list: true,
                ticks: false,
                tabs: false,
                buttons: self.foot(false),
            },
            Phase::Running { request, stopping } => Controls {
                status: match (stopping, request.verb()) {
                    (true, _) => "Stopping…",
                    (false, Verb::Upgrade) => "Upgrading…",
                    (false, Verb::Install) => "Installing…",
                }
                .to_owned(),
                spinner: true,
                list: false,
                ticks: false,
                tabs: false,
                buttons: vec![(Button::Stop, !stopping)],
            },
            Phase::Finished(ran) => Controls {
                status: finish_text(ran),
                spinner: false,
                list: false,
                ticks: false,
                tabs: false,
                buttons: vec![(Button::Done, true)],
            },
        }
    }

    /// The foot's text and spinner while browsing the Install tab, when its
    /// search says something: "Searching Homebrew for “fire”…" with the
    /// spinner while the search runs, or the last line of why it failed.
    fn search_status(&self) -> Option<(String, bool)> {
        let finder = &self.finder;
        if self.tab != Tab::Install {
            return None;
        }
        if finder.searching
            && let Some(query) = &finder.query
        {
            return Some((format!("Searching Homebrew for “{}”…", query.text()), true));
        }
        let failure = finder.failure.as_deref()?;
        Some((last_line(failure).to_owned(), false))
    }

    /// The buttons along the foot of the tab showing; while `browsing`,
    /// each takes clicks when it would do something, and otherwise none
    /// does.
    fn foot(&self, browsing: bool) -> Vec<(Button, bool)> {
        let ticked = browsing && !self.ticks().is_empty();
        match self.tab {
            Tab::Upgrade => {
                let any = browsing && self.packages.keys().any(|key| self.manual_upgrade(key));
                vec![
                    (Button::SelectAll, any),
                    (Button::SelectNone, ticked),
                    (Button::Upgrade, ticked),
                ]
            }
            Tab::Install => vec![(Button::SelectNone, ticked), (Button::Install, ticked)],
        }
    }

    fn browsing(&self) -> bool {
        matches!(self.phase, Phase::Browsing { .. })
    }

    /// The ticks of the tab showing.
    fn ticks(&self) -> &BTreeSet<Key> {
        match self.tab {
            Tab::Upgrade => &self.ticked,
            Tab::Install => &self.finder.ticked,
        }
    }

    fn ticks_mut(&mut self) -> &mut BTreeSet<Key> {
        match self.tab {
            Tab::Upgrade => &mut self.ticked,
            Tab::Install => &mut self.finder.ticked,
        }
    }

    /// Whether `key` can be ticked on the tab showing.
    fn tickable(&self, key: &Key) -> bool {
        match self.tab {
            Tab::Upgrade => self.manual_upgrade(key),
            Tab::Install => self.finder.tickable(key),
        }
    }

    fn manual_upgrade(&self, key: &Key) -> bool {
        self.rules.visible(key) && self.upgradable(key)
    }

    fn upgradable(&self, key: &Key) -> bool {
        self.packages
            .get(key)
            .is_some_and(|package| !package.pinned)
    }

    pub(crate) fn current_version(&self, key: &Key) -> Option<&str> {
        if !self.show_all {
            return None;
        }
        self.relations
            .as_ref()
            .ok()?
            .current
            .get(key)
            .map(String::as_str)
    }

    /// Outdated first, then current packages and any remaining saved choices.
    fn of_kind(&self, kind: Kind) -> impl Iterator<Item = &Key> {
        let current = self
            .relations
            .as_ref()
            .ok()
            .filter(|_| self.show_all)
            .into_iter()
            .flat_map(|info| info.current.keys());
        let saved = self
            .rules
            .ignored
            .union(&self.rules.automatic)
            .filter(|key| !self.packages.contains_key(*key) && self.current_version(key).is_none());
        self.packages
            .keys()
            .chain(current)
            .chain(saved)
            .filter(move |key| key.kind == kind && self.rules.visible(key))
    }

    /// The packages `relation` gives for `key`, when the relations are known.
    fn related<'a>(
        &'a self,
        key: &Key,
        relation: fn(&'a Relations, &Key) -> Vec<&'a Key>,
    ) -> impl Iterator<Item = &'a Key> {
        self.relations
            .as_ref()
            .map(|relations| relation(relations, key))
            .unwrap_or_default()
            .into_iter()
            .filter(|key| self.rules.visible(key))
    }
}

/// "Formulae" or "Casks": a group's title, before its count.
fn plural(kind: Kind) -> &'static str {
    match kind {
        Kind::Formula => "Formulae",
        Kind::Cask => "Casks",
    }
}

/// Whether a package found can be installed: one neither installed nor
/// disabled, as `brew install` would only say an installed one is, and a
/// disabled one's install fails though its dry-run passes.
fn installable(package: &Available) -> bool {
    !package.installed && !package.disabled
}

/// What a package found's title adds: "installed", "disabled" or
/// "deprecated", the first that holds.
fn state_of(package: &Available) -> Option<&'static str> {
    [
        (package.installed, "installed"),
        (package.disabled, "disabled"),
        (package.deprecated, "deprecated"),
    ]
    .into_iter()
    .find_map(|(holds, state)| holds.then_some(state))
}

/// `count` with a comma between each group of three digits: "3,491".
fn thousands(count: usize) -> String {
    let digits = count.to_string();
    let mut text = String::new();
    for (at, digit) in digits.chars().enumerate() {
        if at > 0 && (digits.len() - at).is_multiple_of(3) {
            text.push(',');
        }
        text.push(digit);
    }
    text
}

/// The last line of `text` that is not blank.
fn last_line(text: &str) -> &str {
    text.lines()
        .rev()
        .find(|line| !line.trim().is_empty())
        .unwrap_or_default()
}

/// The names of `request`'s packages: the first [`NAMES_SHOWN`], then "and N
/// more".
fn names(request: &Request) -> String {
    let keys = request.keys();
    let shown: Vec<_> = keys
        .iter()
        .take(NAMES_SHOWN)
        .map(|key| key.name.as_str())
        .collect();
    let mut text = shown.join(", ");
    if keys.len() > NAMES_SHOWN {
        text.push_str(&format!(" and {} more", keys.len() - NAMES_SHOWN));
    }
    text
}

/// How an upgrade or install ended, for the window's foot: "Upgrade
/// finished" or "Install finished", or a line for each run that failed
/// ("brew install --cask failed: …"), then "Stopped" if Stop ended one.
fn finish_text(ran: &Ran) -> String {
    let verb = ran.request.verb();
    let mut lines: Vec<String> = ran
        .runs
        .iter()
        .filter_map(|(kind, ended)| match ended {
            Ended::Failed(reason) => {
                let first = reason.lines().next().unwrap_or_default();
                Some(format!(
                    "brew {} {} failed: {first}",
                    verb.command(),
                    kind.option()
                ))
            }
            Ended::Finished | Ended::Stopped => None,
        })
        .collect();
    if ran.runs.iter().any(|(_, ended)| *ended == Ended::Stopped) {
        lines.push("Stopped".to_owned());
    }
    if lines.is_empty() {
        match verb {
            Verb::Upgrade => "Upgrade finished",
            Verb::Install => "Install finished",
        }
        .to_owned()
    } else {
        lines.join("\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn package(kind: Kind, name: &str, installed: &str, current: &str, pinned: bool) -> Package {
        Package {
            name: name.to_owned(),
            kind,
            installed_version: installed.to_owned(),
            current_version: current.to_owned(),
            pinned,
        }
    }

    /// zstd needs lz4 and xz; libtiff, pinned, needs xz and zstd; the cask
    /// wine-stable needs the cask gstreamer-runtime.
    fn packages() -> Vec<Package> {
        vec![
            package(Kind::Formula, "zstd", "1.5.7_1", "1.6.0", false),
            package(Kind::Formula, "lz4", "1.10.0", "1.11.1", false),
            package(Kind::Formula, "xz", "5.8.4", "5.8.5", false),
            package(Kind::Formula, "libtiff", "4.7.1_1", "4.7.2", true),
            package(Kind::Cask, "wine-stable", "10.0_3", "11.0_1", false),
            package(
                Kind::Cask,
                "gstreamer-runtime",
                "1.26.9,a1",
                "1.28.6,b2",
                false,
            ),
        ]
    }

    fn relations(packages: &[Package]) -> Result<Relations, String> {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/info-installed.json");
        let json = std::fs::read_to_string(&path).expect("the info fixture");
        Ok(crate::relations::parse(&json, packages).expect("the fixture lists them"))
    }

    fn window() -> Window {
        let packages = packages();
        let mut window = Window::default();
        window.set_list(&packages, &relations(&packages));
        window
    }

    fn formula(name: &str) -> Key {
        Key::new(Kind::Formula, name)
    }

    fn cask(name: &str) -> Key {
        Key::new(Kind::Cask, name)
    }

    fn top(key: Key) -> Node {
        Node::Package(key, Offers::Both)
    }

    fn titles(window: &Window, nodes: &[Node]) -> Vec<String> {
        nodes.iter().map(|node| window.row(node).title).collect()
    }

    fn ticked(window: &Window, node: &Node) -> Tick {
        window.row(node).tick
    }

    #[test]
    fn groups_count_their_packages_and_list_them_by_name() {
        let window = window();
        let roots = window.roots();
        assert_eq!(titles(&window, &roots), ["Formulae (4)", "Casks (2)"]);
        assert_eq!(
            titles(&window, &window.children(&roots[0])),
            ["libtiff (pinned)", "lz4", "xz", "zstd"]
        );
        assert_eq!(
            titles(&window, &window.children(&roots[1])),
            ["gstreamer-runtime", "wine-stable"]
        );
        assert!(Window::default().roots().is_empty());
    }

    #[test]
    fn a_rows_versions_cut_a_casks_at_its_comma() {
        let window = window();
        let row = window.row(&top(cask("gstreamer-runtime")));
        assert_eq!(
            (row.installed.as_str(), row.available.as_str()),
            ("1.26.9", "1.28.6")
        );
        let row = window.row(&top(formula("zstd")));
        assert_eq!(
            (row.installed.as_str(), row.available.as_str()),
            ("1.5.7_1", "1.6.0")
        );
        let group = window.row(&Node::Group(Kind::Formula));
        assert_eq!((group.installed.as_str(), group.tick), ("", Tick::None));
    }

    #[test]
    fn a_package_shows_needs_and_used_by_with_counts_and_leaves_out_empty_ones() {
        let window = window();
        let zstd = window.children(&top(formula("zstd")));
        assert_eq!(
            zstd,
            [Node::Needs(formula("zstd")), Node::UsedBy(formula("zstd"))]
        );
        assert_eq!(titles(&window, &zstd), ["Needs (2)", "Used by (1)"]);
        assert_eq!(titles(&window, &window.children(&zstd[0])), ["lz4", "xz"]);
        assert_eq!(
            titles(&window, &window.children(&zstd[1])),
            ["libtiff (pinned)"]
        );
        let lz4 = window.children(&top(formula("lz4")));
        assert_eq!(titles(&window, &lz4), ["Used by (1)"]);
        let libtiff = window.children(&top(formula("libtiff")));
        assert_eq!(titles(&window, &libtiff), ["Needs (2)"]);
        assert_eq!(
            window.children(&top(cask("wine-stable"))),
            [Node::Needs(cask("wine-stable"))]
        );
    }

    #[test]
    fn a_row_under_needs_offers_only_needs_and_under_used_by_only_used_by() {
        let window = window();
        let under_needs = window.children(&Node::Needs(formula("libtiff")));
        assert_eq!(
            under_needs,
            [
                Node::Package(formula("xz"), Offers::Needs),
                Node::Package(formula("zstd"), Offers::Needs),
            ]
        );
        // zstd under libtiff's Needs: its own Needs, not its Used by.
        assert_eq!(
            window.children(&under_needs[1]),
            [Node::Needs(formula("zstd"))]
        );
        // xz needs nothing, so under Needs it does not expand.
        assert!(window.children(&under_needs[0]).is_empty());
        let under_used_by = window.children(&Node::UsedBy(formula("lz4")));
        assert_eq!(
            under_used_by,
            [Node::Package(formula("zstd"), Offers::UsedBy)]
        );
        assert_eq!(
            window.children(&under_used_by[0]),
            [Node::UsedBy(formula("zstd"))]
        );
    }

    #[test]
    fn a_pinned_row_has_no_tick_box_and_says_so() {
        let mut window = window();
        let libtiff = top(formula("libtiff"));
        assert_eq!(window.row(&libtiff).title, "libtiff (pinned)");
        assert_eq!(ticked(&window, &libtiff), Tick::Pinned);
        window.set_ticked(&formula("libtiff"), true);
        assert_eq!(window.request(), None, "a pinned package is never ticked");
    }

    #[test]
    fn failed_relations_show_under_each_package() {
        let mut window = Window::default();
        let reason = "brew info failed: brew exited with status 1\nError: a tap is gone".to_owned();
        window.set_list(&packages(), &Err(reason));
        let zstd = window.children(&top(formula("zstd")));
        assert_eq!(
            titles(&window, &zstd),
            ["Dependencies unknown: brew info failed: brew exited with status 1"]
        );
        assert!(window.children(&zstd[0]).is_empty());
        window.set_ticked(&formula("zstd"), true);
        assert!(window.request().is_some(), "ticking still works");
    }

    #[test]
    fn a_tick_anywhere_ticks_the_package_everywhere() {
        let mut window = window();
        let under_needs = Node::Package(formula("lz4"), Offers::Needs);
        window.set_ticked(&formula("lz4"), true);
        assert_eq!(ticked(&window, &under_needs), Tick::Box(true));
        assert_eq!(ticked(&window, &top(formula("lz4"))), Tick::Box(true));
        assert_eq!(ticked(&window, &top(formula("zstd"))), Tick::Box(false));
        window.set_ticked(&formula("lz4"), false);
        assert_eq!(ticked(&window, &top(formula("lz4"))), Tick::Box(false));
    }

    #[test]
    fn select_all_skips_pinned_packages_and_select_none_clears() {
        let mut window = window();
        window.select_all();
        let request = window.request().expect("a request");
        assert_eq!(
            request.keys(),
            [
                formula("lz4"),
                formula("xz"),
                formula("zstd"),
                cask("gstreamer-runtime"),
                cask("wine-stable"),
            ]
        );
        window.select_none();
        assert_eq!(window.request(), None);
    }

    #[test]
    fn the_ticks_make_an_upgrade_request() {
        let mut window = window();
        window.set_ticked(&formula("zstd"), true);
        window.set_ticked(&cask("wine-stable"), true);
        let expected =
            Request::new(Verb::Upgrade, [formula("zstd"), cask("wine-stable")]).expect("a request");
        assert_eq!(window.request(), Some(expected.clone()));
        assert_eq!(window.ask(), Some(expected));
    }

    #[test]
    fn a_new_list_keeps_ticks_on_packages_still_outdated_and_unpinned() {
        let mut window = window();
        for key in [formula("zstd"), formula("xz"), cask("wine-stable")] {
            window.set_ticked(&key, true);
        }
        // xz is no longer outdated, and wine-stable is now pinned.
        let packages = vec![
            package(Kind::Formula, "zstd", "1.5.7_1", "1.6.0", false),
            package(Kind::Formula, "lz4", "1.10.0", "1.11.1", false),
            package(Kind::Cask, "wine-stable", "10.0_3", "11.0_1", true),
        ];
        window.set_list(&packages, &relations(&packages));
        let request = window.request().expect("a request");
        assert_eq!(request.keys(), [formula("zstd")]);
    }

    /// A window that has asked about `keys` and heard `result`.
    fn asked(keys: &[Key], result: Result<Vec<String>, String>) -> Window {
        let mut window = window();
        for key in keys {
            window.set_ticked(key, true);
        }
        let request = window.ask().expect("something is ticked");
        window.planned(&Plan { request, result });
        window
    }

    fn buttons(window: &Window) -> Vec<(Button, bool)> {
        window.controls().buttons
    }

    #[test]
    fn upgrade_is_enabled_only_while_browsing_with_a_tick() {
        let mut window = window();
        assert_eq!(
            buttons(&window),
            [
                (Button::SelectAll, true),
                (Button::SelectNone, false),
                (Button::Upgrade, false),
            ]
        );
        assert_eq!(window.controls().status, "0 ticked");
        assert_eq!(window.ask(), None, "nothing is ticked");
        window.set_ticked(&formula("zstd"), true);
        assert_eq!(
            buttons(&window),
            [
                (Button::SelectAll, true),
                (Button::SelectNone, true),
                (Button::Upgrade, true),
            ]
        );
        assert_eq!(window.controls().status, "1 ticked");
        let request = window.ask().expect("a request");
        assert_eq!(window.phase(), &Phase::Planning(request));
        assert_eq!(window.ask(), None, "already asking");
    }

    #[test]
    fn the_phases_from_ticking_to_the_end_of_an_upgrade() {
        let mut window = asked(&[formula("zstd")], Ok(vec!["plan\n".to_owned()]));
        let Phase::Confirming { request, plan } = window.phase().clone() else {
            panic!("not confirming: {:?}", window.phase());
        };
        assert_eq!(plan, "plan");
        assert_eq!(window.confirm(), Some(request.clone()));
        assert_eq!(
            window.phase(),
            &Phase::Running {
                request: request.clone(),
                stopping: false
            }
        );
        let ran = Ran {
            request,
            runs: vec![(Kind::Formula, Ended::Finished)],
        };
        window.ran(&ran);
        assert_eq!(window.phase(), &Phase::Finished(ran));
        window.done();
        assert_eq!(window.phase(), &Phase::Browsing { notice: None });
    }

    #[test]
    fn a_failed_plan_goes_back_to_the_tree_with_its_reason() {
        let reason = "brew upgrade --dry-run --formula zstd failed: brew exited with status 1";
        let mut window = asked(&[formula("zstd")], Err(reason.to_owned()));
        assert_eq!(
            window.phase(),
            &Phase::Browsing {
                notice: Some(reason.to_owned())
            }
        );
        assert_eq!(window.controls().status, reason);
        assert_eq!(window.confirm(), None, "nothing to confirm");
        window.set_ticked(&formula("lz4"), true);
        assert_eq!(window.controls().status, "2 ticked", "a tick clears it");
        assert!(window.ask().is_some(), "the ticks stay and work");
    }

    #[test]
    fn cancel_goes_back_to_the_tree_with_the_ticks_as_they_were() {
        let mut window = asked(&[formula("zstd"), cask("wine-stable")], Ok(vec![]));
        window.cancel();
        assert_eq!(window.phase(), &Phase::Browsing { notice: None });
        let request = window.request().expect("still ticked");
        assert_eq!(request.keys(), [formula("zstd"), cask("wine-stable")]);
    }

    #[test]
    fn a_plan_for_another_request_or_out_of_turn_changes_nothing() {
        let mut window = window();
        window.set_ticked(&formula("zstd"), true);
        let other = Request::new(Verb::Upgrade, [formula("lz4")]).expect("a request");
        let plan = Plan {
            request: other,
            result: Ok(vec!["plan".to_owned()]),
        };
        window.planned(&plan);
        assert_eq!(window.phase(), &Phase::Browsing { notice: None });
        let asked = window.ask().expect("a request");
        window.planned(&plan);
        assert_eq!(window.phase(), &Phase::Planning(asked));
    }

    #[test]
    fn the_tree_is_locked_from_asking_until_the_upgrade_is_done() {
        let mut window = window();
        window.set_ticked(&formula("zstd"), true);
        window.ask();
        window.set_ticked(&formula("lz4"), true);
        window.select_all();
        window.select_none();
        let request = window.request().expect("a request");
        assert_eq!(request.keys(), [formula("zstd")]);
    }

    #[test]
    fn each_phase_has_its_buttons_and_status() {
        let mut window = window();
        window.set_ticked(&formula("zstd"), true);
        window.ask();
        let planning = window.controls();
        assert_eq!(planning.status, "Asking Homebrew what it would upgrade…");
        assert!(planning.spinner && planning.list && !planning.ticks);
        assert!(planning.buttons.iter().all(|(_, enabled)| !enabled));
        let request = window.request().expect("a request");
        window.planned(&Plan {
            request,
            result: Ok(vec![]),
        });
        let confirming = window.controls();
        assert_eq!(confirming.status, "1 ticked");
        assert!(!confirming.spinner && confirming.list && !confirming.ticks);
        assert!(confirming.buttons.iter().all(|(_, enabled)| !enabled));
        window.confirm();
        let upgrading = window.controls();
        assert_eq!(upgrading.status, "Upgrading…");
        assert!(upgrading.spinner && !upgrading.list && !upgrading.ticks);
        assert_eq!(upgrading.buttons, [(Button::Stop, true)]);
        assert!(window.stop(), "the worker is told");
        assert!(!window.stop(), "once");
        let stopping = window.controls();
        assert_eq!(stopping.status, "Stopping…");
        assert_eq!(stopping.buttons, [(Button::Stop, false)]);
        let request = window.request().expect("a request");
        window.ran(&Ran {
            request,
            runs: vec![(Kind::Formula, Ended::Stopped)],
        });
        let finished = window.controls();
        assert_eq!(finished.status, "Stopped");
        assert!(!finished.spinner && !finished.list);
        assert_eq!(finished.buttons, [(Button::Done, true)]);
    }

    #[test]
    fn each_button_has_its_title() {
        let titles = [
            Button::SelectAll,
            Button::SelectNone,
            Button::Upgrade,
            Button::Install,
            Button::Stop,
            Button::Done,
        ]
        .map(Button::title);
        assert_eq!(
            titles,
            [
                "Select All",
                "Select None",
                "Upgrade…",
                "Install…",
                "Stop",
                "Done"
            ]
        );
    }

    #[test]
    fn the_box_names_up_to_three_ticked_packages() {
        let informative = |keys: &[Key]| {
            asked(keys, Ok(vec!["==> Would upgrade\n".to_owned()]))
                .confirmation()
                .expect("the box shows")
                .informative
        };
        let rest = "Homebrew would do what is listed below, which can include packages the \
                    ticked ones need and packages that use them. An upgrade cannot be undone.";
        assert_eq!(
            informative(&[formula("zstd")]),
            format!("You ticked zstd. {rest}")
        );
        assert_eq!(
            informative(&[formula("zstd"), formula("lz4"), cask("wine-stable")]),
            format!("You ticked lz4, zstd, wine-stable. {rest}")
        );
        let five = [
            formula("zstd"),
            formula("lz4"),
            formula("xz"),
            cask("wine-stable"),
            cask("gstreamer-runtime"),
        ];
        assert_eq!(
            informative(&five),
            format!("You ticked lz4, xz, zstd and 2 more. {rest}")
        );
        let confirmation = asked(&five, Ok(vec!["a\n".to_owned(), "b\n".to_owned()]))
            .confirmation()
            .expect("the box shows");
        assert_eq!(confirmation.message, "Upgrade with Homebrew?");
        assert_eq!(confirmation.plan, "a\n\nb");
    }

    #[test]
    fn a_plan_brew_printed_nothing_for_says_so() {
        let window = asked(&[formula("zstd")], Ok(vec!["\n".to_owned()]));
        let confirmation = window.confirmation().expect("the box shows");
        assert_eq!(confirmation.plan, "Homebrew listed nothing to upgrade.");
    }

    fn finish(runs: Vec<(Kind, Ended)>) -> String {
        finish_of(Verb::Upgrade, runs)
    }

    fn finish_of(verb: Verb, runs: Vec<(Kind, Ended)>) -> String {
        let request =
            Request::new(verb, [formula("zstd"), cask("wine-stable")]).expect("a request");
        finish_text(&Ran { request, runs })
    }

    #[test]
    fn the_finish_says_how_the_upgrade_ended() {
        assert_eq!(
            finish(vec![
                (Kind::Formula, Ended::Finished),
                (Kind::Cask, Ended::Finished)
            ]),
            "Upgrade finished"
        );
        assert_eq!(
            finish(vec![
                (Kind::Formula, Ended::Finished),
                (
                    Kind::Cask,
                    Ended::Failed("brew exited with status 1\nError: x".to_owned())
                ),
            ]),
            "brew upgrade --cask failed: brew exited with status 1"
        );
        assert_eq!(
            finish(vec![
                (Kind::Formula, Ended::Stopped),
                (Kind::Cask, Ended::Stopped)
            ]),
            "Stopped"
        );
        assert_eq!(
            finish(vec![
                (
                    Kind::Formula,
                    Ended::Failed("cannot run /opt/homebrew/bin/brew".to_owned())
                ),
                (Kind::Cask, Ended::Stopped),
            ]),
            "brew upgrade --formula failed: cannot run /opt/homebrew/bin/brew\nStopped"
        );
    }

    #[test]
    fn the_finish_says_how_the_install_ended() {
        let install = |runs| finish_of(Verb::Install, runs);
        assert_eq!(
            install(vec![
                (Kind::Formula, Ended::Finished),
                (Kind::Cask, Ended::Finished)
            ]),
            "Install finished"
        );
        assert_eq!(
            install(vec![
                (Kind::Formula, Ended::Finished),
                (
                    Kind::Cask,
                    Ended::Failed("brew exited with status 1\nError: x".to_owned())
                ),
            ]),
            "brew install --cask failed: brew exited with status 1"
        );
        assert_eq!(
            install(vec![
                (
                    Kind::Formula,
                    Ended::Failed("cannot run /opt/homebrew/bin/brew".to_owned())
                ),
                (Kind::Cask, Ended::Stopped),
            ]),
            "brew install --formula failed: cannot run /opt/homebrew/bin/brew\nStopped"
        );
    }

    #[test]
    fn the_output_keeps_the_last_10000_lines() {
        let mut window = window();
        for line in 0..OUTPUT_LINES + 2 {
            let dropped = window.output_line(&line.to_string());
            assert_eq!(dropped, line >= OUTPUT_LINES, "line {line}");
        }
        let output: Vec<_> = window.output().collect();
        assert_eq!(output.len(), OUTPUT_LINES);
        assert_eq!(output[0], "2");
        assert_eq!(output[OUTPUT_LINES - 1], (OUTPUT_LINES + 1).to_string());
    }

    /// A window whose upgrade of zstd runs.
    fn upgrading() -> Window {
        let mut window = asked(&[formula("zstd")], Ok(vec![]));
        window.confirm().expect("the box was showing");
        window
    }

    #[test]
    fn quit_asks_only_while_an_upgrade_runs() {
        let mut window = window();
        assert!(!window.quit_asks());
        assert_eq!(window.stop_and_quit(), Quit::Now);
        let mut window = upgrading();
        assert!(window.quit_asks());
        let request = Request::new(Verb::Upgrade, [formula("zstd")]).expect("a request");
        window.ran(&Ran {
            request,
            runs: vec![(Kind::Formula, Ended::Finished)],
        });
        assert!(!window.quit_asks(), "the upgrade ended");
        assert!(!window.quitting());
    }

    #[test]
    fn stop_and_quit_stops_once_and_quits_after_the_upgrade() {
        let mut window = upgrading();
        assert_eq!(window.stop_and_quit(), Quit::AfterRun { stop: true });
        assert!(window.quitting());
        assert_eq!(window.controls().status, "Stopping…");
        assert_eq!(window.stop_and_quit(), Quit::AfterRun { stop: false });
        let mut window = upgrading();
        assert!(window.stop(), "Stop came first");
        assert_eq!(window.stop_and_quit(), Quit::AfterRun { stop: false });
        assert!(window.quitting());
    }

    /// The end of the upgrade [`upgrading`] runs, as `ended` says.
    fn upgrade_ran(ended: Ended) -> Ran {
        Ran {
            request: Request::new(Verb::Upgrade, [formula("zstd")]).expect("a request"),
            runs: vec![(Kind::Formula, ended)],
        }
    }

    fn ask_upgrade() -> QuitAsked {
        QuitAsked::Ask("Stop the upgrade and quit?".to_owned())
    }

    #[test]
    fn with_no_run_every_quit_is_at_once() {
        let browsing = window();
        let mut planning = window();
        planning.set_ticked(&formula("zstd"), true);
        planning.ask().expect("a request");
        let confirming = asked(&[formula("zstd")], Ok(vec![]));
        let mut finished = upgrading();
        finished.ran(&upgrade_ran(Ended::Finished));
        for (phase, mut window) in [
            ("browsing", browsing),
            ("planning", planning),
            ("the chicken box", confirming),
            ("finished", finished),
        ] {
            assert_eq!(window.quit(), QuitAsked::Now, "{phase}");
            assert_eq!(window.should_terminate(), QuitAsked::Now, "{phase}");
            assert!(!window.take_reply(), "{phase}: AppKit waits");
        }
    }

    #[test]
    fn during_an_upgrade_a_quit_asks_once_and_appkit_waits_for_the_answer() {
        let mut window = upgrading();
        assert_eq!(window.quit(), ask_upgrade());
        assert_eq!(window.quit(), QuitAsked::Wait, "the question shows");
        assert!(!window.take_reply(), "AppKit asked nothing");
        let mut window = upgrading();
        assert_eq!(window.should_terminate(), ask_upgrade());
        assert_eq!(window.should_terminate(), QuitAsked::Wait);
        assert!(window.take_reply(), "AppKit waits");
        assert!(!window.take_reply(), "and is answered once");
        let mut window = upgrading();
        assert_eq!(window.quit(), ask_upgrade());
        assert_eq!(
            window.should_terminate(),
            QuitAsked::Wait,
            "AppKit asks while Quit's question shows"
        );
        assert!(window.take_reply(), "and waits for its answer");
    }

    #[test]
    fn cancel_answers_appkit_no_if_it_waits_and_the_next_quit_asks_again() {
        let mut window = upgrading();
        assert!(!window.cancel_quit(), "no question shows");
        window.quit();
        assert!(!window.cancel_quit(), "AppKit does not wait");
        assert_eq!(window.quit(), ask_upgrade(), "asked again");
        window.should_terminate();
        assert!(window.cancel_quit(), "AppKit waits: it gets no");
        assert!(!window.take_reply(), "it was answered");
        assert_eq!(window.should_terminate(), ask_upgrade(), "asked again");
        assert!(window.cancel_quit());
        assert!(!window.cancel_quit(), "once");
        assert!(!window.quitting());
        assert!(
            matches!(
                window.phase(),
                Phase::Running {
                    stopping: false,
                    ..
                }
            ),
            "the upgrade goes on"
        );
    }

    #[test]
    fn after_stop_and_quit_every_quit_waits_for_the_run_to_end() {
        let mut window = upgrading();
        window.quit();
        assert_eq!(window.stop_and_quit(), Quit::AfterRun { stop: true });
        assert!(!window.cancel_quit(), "the question went");
        assert_eq!(window.quit(), QuitAsked::Wait);
        assert_eq!(window.should_terminate(), QuitAsked::Wait);
        assert!(window.take_reply(), "AppKit waits");
        let mut window = upgrading();
        window.should_terminate();
        assert_eq!(window.stop_and_quit(), Quit::AfterRun { stop: true });
        assert!(!window.cancel_quit(), "the question went");
        window.ran(&upgrade_ran(Ended::Stopped));
        assert!(window.quitting());
        assert!(window.take_reply(), "AppKit gets yes as the app quits");
    }

    #[test]
    fn a_run_that_ends_while_the_question_shows_quits() {
        let mut window = upgrading();
        window.should_terminate();
        assert_eq!(window.ran(&upgrade_ran(Ended::Finished)), None);
        assert!(window.quitting());
        assert!(!window.cancel_quit(), "the question went with the run");
        assert!(window.take_reply(), "AppKit gets yes as the app quits");
        let mut window = upgrading();
        window.quit();
        window.ran(&upgrade_ran(Ended::Finished));
        assert!(window.quitting());
        assert!(!window.take_reply(), "AppKit asked nothing");
        let mut window = upgrading();
        window.quit();
        window.cancel_quit();
        window.ran(&upgrade_ran(Ended::Finished));
        assert!(!window.quitting(), "the question was answered: Cancel");
        let mut window = asked_to_install(&[formula("go")], Ok(vec![]));
        let request = window.confirm().expect("the box was showing");
        assert_eq!(
            window.should_terminate(),
            QuitAsked::Ask("Stop the install and quit?".to_owned())
        );
        let ran = Ran {
            request,
            runs: vec![(Kind::Formula, Ended::Finished)],
        };
        assert_eq!(window.ran(&ran), None, "no search as the app quits");
        assert!(window.quitting());
    }

    #[test]
    fn an_upgrade_starts_with_no_output() {
        let mut window = asked(&[formula("zstd")], Ok(vec![]));
        window.output_line("from before");
        window.confirm();
        assert_eq!(window.output().count(), 0);
    }

    fn query(text: &str) -> Query {
        Query::new(text).expect("a query")
    }

    /// The packages of `info-found.json` as a search for "fire" would give
    /// them: 3 of the 6 formulae found, and 5 of the 16 casks.
    fn fire() -> Search {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/info-found.json");
        let json = std::fs::read_to_string(&path).expect("the info fixture");
        let listed = |kind, count| Listed {
            count,
            packages: crate::search::parse_info(&json, kind).expect("the fixture parses"),
        };
        Search {
            query: query("fire"),
            result: Ok(Results {
                formulae: listed(Kind::Formula, 6),
                casks: listed(Kind::Cask, 16),
            }),
        }
    }

    /// What [`fire`] found.
    fn fire_results() -> Results {
        fire().result.expect("fire() succeeds")
    }

    /// The answer to a search for `text` that found `results`.
    fn answer(text: &str, results: Results) -> Search {
        Search {
            query: query(text),
            result: Ok(results),
        }
    }

    /// A window on the Install tab that searched for "fire" and heard
    /// [`fire`].
    fn found() -> Window {
        let mut window = window();
        window.open(Tab::Install);
        window.search("fire").expect("the search is sent");
        window.searched(&fire());
        window
    }

    fn found_titles(window: &Window, rows: &[Found]) -> Vec<String> {
        rows.iter().map(|row| window.found_row(row).title).collect()
    }

    fn found_tick(window: &Window, key: Key) -> Tick {
        window.found_row(&Found::Package(key)).tick
    }

    fn keys(window: &Window) -> Option<Vec<Key>> {
        window.request().map(|request| request.keys())
    }

    #[test]
    fn the_window_opens_on_the_upgrade_tab_and_switches_only_while_browsing() {
        let mut window = window();
        assert_eq!(window.tab(), Tab::Upgrade);
        assert_eq!(Tab::Upgrade.title(), "Upgrade Homebrew Packages");
        assert_eq!(Tab::Install.title(), "Install Homebrew Packages");
        assert_eq!(Tab::Upgrade.label(), "Upgrade");
        assert_eq!(Tab::Install.label(), "Install");
        window.open(Tab::Install);
        assert_eq!(window.tab(), Tab::Install);
        window.open(Tab::Upgrade);
        assert_eq!(window.tab(), Tab::Upgrade);
        window.set_ticked(&formula("zstd"), true);
        let request = window.ask().expect("a request");
        window.open(Tab::Install);
        assert_eq!(window.tab(), Tab::Upgrade, "not while asking");
        window.planned(&Plan {
            request: request.clone(),
            result: Ok(vec![]),
        });
        window.open(Tab::Install);
        assert_eq!(window.tab(), Tab::Upgrade, "not with the box up");
        window.confirm();
        window.open(Tab::Install);
        assert_eq!(window.tab(), Tab::Upgrade, "not during a run");
        window.ran(&Ran {
            request,
            runs: vec![(Kind::Formula, Ended::Finished)],
        });
        window.open(Tab::Install);
        assert_eq!(window.tab(), Tab::Upgrade, "not before Done");
        window.done();
        window.open(Tab::Install);
        assert_eq!(window.tab(), Tab::Install);
    }

    #[test]
    fn the_tabs_take_clicks_only_while_browsing() {
        let tabs = |window: &Window| window.controls().tabs;
        let mut window = window();
        assert!(tabs(&window));
        window.set_ticked(&formula("zstd"), true);
        let request = window.ask().expect("a request");
        assert!(!tabs(&window), "asking");
        window.planned(&Plan {
            request: request.clone(),
            result: Ok(vec![]),
        });
        assert!(!tabs(&window), "the box");
        window.confirm();
        assert!(!tabs(&window), "running");
        window.ran(&Ran {
            request,
            runs: vec![(Kind::Formula, Ended::Finished)],
        });
        assert!(!tabs(&window), "finished");
        window.done();
        assert!(tabs(&window));
    }

    #[test]
    fn a_switch_clears_the_reason_a_plan_failed() {
        let mut window = asked(&[formula("zstd")], Err("brew failed".to_owned()));
        window.open(Tab::Upgrade);
        assert_eq!(window.controls().status, "brew failed", "no switch");
        window.open(Tab::Install);
        assert_eq!(window.phase(), &Phase::Browsing { notice: None });
    }

    #[test]
    fn the_list_has_a_group_per_kind_found_with_the_count_of_all() {
        let window = found();
        let roots = window.found_roots();
        assert_eq!(
            roots,
            [Found::Group(Kind::Formula), Found::Group(Kind::Cask)]
        );
        assert_eq!(
            found_titles(&window, &roots),
            ["Formulae (6)", "Casks (16)"]
        );
        let more =
            |count: usize| format!("{count} more not shown: a longer text narrows the search");
        assert_eq!(
            found_titles(&window, &window.found_children(&roots[0])),
            ["arrayfire", "gh (installed)", "go", &more(3)]
        );
        assert_eq!(
            found_titles(&window, &window.found_children(&roots[1])),
            [
                "firefox",
                "firefox@nightly",
                "claude (installed)",
                "firebase-admin (disabled)",
                "firefly-shimmer (deprecated)",
                &more(11)
            ]
        );
        assert!(
            window
                .found_children(&Found::Package(formula("go")))
                .is_empty()
        );
        assert!(window.found_children(&Found::More(Kind::Cask)).is_empty());
        assert!(Window::default().found_roots().is_empty());
    }

    #[test]
    fn a_group_that_lists_all_it_found_has_no_more_row_and_a_kind_found_none_has_no_group() {
        let mut window = window();
        window.open(Tab::Install);
        window.search("go");
        let mut results = fire_results();
        results.formulae.count = 3;
        results.casks = Listed::default();
        window.searched(&answer("go", results));
        let roots = window.found_roots();
        assert_eq!(roots, [Found::Group(Kind::Formula)]);
        assert_eq!(
            found_titles(&window, &window.found_children(&roots[0])),
            ["arrayfire", "gh (installed)", "go"]
        );
    }

    #[test]
    fn counts_have_a_comma_between_each_three_digits() {
        let mut window = window();
        window.open(Tab::Install);
        window.search("a");
        let mut results = fire_results();
        results.formulae.count = 3_591;
        window.searched(&answer("a", results));
        let rows = window.found_children(&Found::Group(Kind::Formula));
        assert_eq!(
            found_titles(&window, &[Found::Group(Kind::Formula), rows[3].clone()]),
            [
                "Formulae (3,591)",
                "3,588 more not shown: a longer text narrows the search"
            ]
        );
        let texts = [0, 999, 1_000, 12_345, 1_234_567].map(thousands);
        assert_eq!(texts, ["0", "999", "1,000", "12,345", "1,234,567"]);
    }

    #[test]
    fn a_found_row_shows_its_version_cut_at_a_comma_and_its_description() {
        let window = found();
        let row = window.found_row(&Found::Package(cask("firefox@nightly")));
        assert_eq!(
            (row.version.as_str(), row.description.as_str()),
            ("164.0a1", "(Mozilla Firefox Nightly) Web browser")
        );
        let row = window.found_row(&Found::Package(formula("arrayfire")));
        assert_eq!(
            (row.version.as_str(), row.description.as_str()),
            ("3.10.1", "General purpose GPU library")
        );
        let group = window.found_row(&Found::Group(Kind::Cask));
        assert_eq!(
            (group.version.as_str(), group.description.as_str()),
            ("", "")
        );
        assert_eq!(group.tick, Tick::None);
        let more = window.found_row(&Found::More(Kind::Cask));
        assert_eq!((more.version.as_str(), more.tick), ("", Tick::None));
    }

    #[test]
    fn installed_and_disabled_packages_have_no_tick_box_and_deprecated_ones_have_one() {
        let mut window = found();
        assert_eq!(found_tick(&window, cask("claude")), Tick::None);
        assert_eq!(found_tick(&window, formula("gh")), Tick::None);
        assert_eq!(found_tick(&window, cask("firebase-admin")), Tick::None);
        assert_eq!(
            found_tick(&window, cask("firefly-shimmer")),
            Tick::Box(false)
        );
        for key in [
            cask("claude"),
            formula("gh"),
            cask("firebase-admin"),
            cask("firefly-shimmer"),
            cask("firefox-not-found"),
        ] {
            window.set_ticked(&key, true);
        }
        assert_eq!(keys(&window), Some(vec![cask("firefly-shimmer")]));
        assert_eq!(
            found_tick(&window, cask("firefly-shimmer")),
            Tick::Box(true)
        );
        window.set_ticked(&cask("firefly-shimmer"), false);
        assert_eq!(keys(&window), None);
    }

    #[test]
    fn a_blank_text_sends_nothing_and_empties_the_list_and_its_ticks() {
        let mut window = found();
        window.set_ticked(&formula("go"), true);
        assert_eq!(window.search(" \t"), None);
        assert!(window.found_roots().is_empty());
        assert_eq!(keys(&window), None);
        assert_eq!(window.controls().status, "0 ticked");
        window.searched(&fire());
        assert!(
            window.found_roots().is_empty(),
            "the answer for the text before it is too late"
        );
    }

    #[test]
    fn a_text_is_sent_once_and_shows_that_homebrew_is_searched() {
        let mut window = window();
        window.open(Tab::Install);
        assert_eq!(window.search(" fire "), Some(query("fire")));
        let controls = window.controls();
        assert_eq!(controls.status, "Searching Homebrew for “fire”…");
        assert!(controls.spinner);
        assert_eq!(window.search("fire"), None, "its search runs");
        window.searched(&fire());
        let controls = window.controls();
        assert_eq!(controls.status, "0 ticked");
        assert!(!controls.spinner);
        assert_eq!(window.search("fire"), Some(query("fire")), "answered");
    }

    #[test]
    fn the_upgrade_tab_does_not_show_the_search() {
        let mut window = window();
        window.open(Tab::Install);
        window.search("fire");
        window.open(Tab::Upgrade);
        let controls = window.controls();
        assert_eq!(controls.status, "0 ticked");
        assert!(!controls.spinner);
    }

    #[test]
    fn an_answer_for_an_older_text_changes_nothing() {
        let mut window = window();
        window.open(Tab::Install);
        window.search("fire");
        window.search("wget");
        window.searched(&fire());
        assert!(window.found_roots().is_empty());
        assert_eq!(window.controls().status, "Searching Homebrew for “wget”…");
        window.searched(&answer("wget", fire_results()));
        assert_eq!(window.found_roots().len(), 2);
        assert_eq!(window.controls().status, "0 ticked");
    }

    #[test]
    fn a_failed_search_empties_the_list_and_shows_its_reasons_last_line() {
        let mut window = found();
        window.set_ticked(&formula("go"), true);
        window.search("zzqqxx");
        window.searched(&Search {
            query: query("zzqqxx"),
            result: Err(
                "brew exited with status 1\nError: No formulae or casks found for \"zzqqxx\".\n\n"
                    .to_owned(),
            ),
        });
        assert!(window.found_roots().is_empty());
        assert_eq!(keys(&window), None);
        let controls = window.controls();
        assert_eq!(
            controls.status,
            "Error: No formulae or casks found for \"zzqqxx\"."
        );
        assert!(!controls.spinner);
        window.search("fire");
        assert_eq!(window.controls().status, "Searching Homebrew for “fire”…");
        window.searched(&Search {
            query: query("fire"),
            result: Err("brew info failed: timed out after 5 min".to_owned()),
        });
        assert_eq!(
            window.controls().status,
            "brew info failed: timed out after 5 min"
        );
        window.searched(&fire());
        assert_eq!(window.controls().status, "0 ticked", "a list clears it");
    }

    #[test]
    fn a_new_list_keeps_ticks_only_on_packages_it_holds_that_can_be_ticked() {
        let mut window = found();
        for key in [
            formula("arrayfire"),
            formula("go"),
            cask("firefly-shimmer"),
            cask("firefox"),
        ] {
            window.set_ticked(&key, true);
        }
        // The new list leaves arrayfire out and finds firefox installed.
        let mut results = fire_results();
        results
            .formulae
            .packages
            .retain(|package| package.name != "arrayfire");
        for package in &mut results.casks.packages {
            package.installed |= package.name == "firefox";
        }
        window.search("fir");
        window.searched(&answer("fir", results));
        assert_eq!(
            keys(&window),
            Some(vec![formula("go"), cask("firefly-shimmer")])
        );
    }

    #[test]
    fn the_search_field_does_nothing_outside_browsing() {
        let mut window = found();
        window.set_ticked(&formula("go"), true);
        window.ask();
        assert_eq!(window.search("wget"), None);
        assert_eq!(window.search(""), None);
        assert_eq!(window.found_roots().len(), 2, "the list stays");
    }

    #[test]
    fn a_search_or_a_blank_text_clears_the_reason_a_plan_failed() {
        let failed = || {
            let mut window = found();
            window.set_ticked(&formula("go"), true);
            let request = window.ask().expect("a request");
            window.planned(&Plan {
                request,
                result: Err("brew failed".to_owned()),
            });
            assert_eq!(window.controls().status, "brew failed");
            window
        };
        let mut window = failed();
        assert_eq!(window.search("fire"), Some(query("fire")));
        assert_eq!(window.controls().status, "Searching Homebrew for “fire”…");
        let mut window = failed();
        window.search("");
        assert_eq!(window.controls().status, "0 ticked");
    }

    #[test]
    fn each_tab_keeps_its_own_ticks_and_makes_its_own_request() {
        let mut window = found();
        window.set_ticked(&formula("go"), true);
        window.open(Tab::Upgrade);
        assert_eq!(window.request(), None, "the Install tab's ticks stay there");
        window.set_ticked(&formula("go"), true);
        assert_eq!(window.request(), None, "go is not in the tree");
        window.set_ticked(&formula("zstd"), true);
        let upgrade = Request::new(Verb::Upgrade, [formula("zstd")]).expect("a request");
        assert_eq!(window.request(), Some(upgrade));
        window.open(Tab::Install);
        window.set_ticked(&formula("zstd"), true);
        let install = Request::new(Verb::Install, [formula("go")]).expect("a request");
        assert_eq!(window.request(), Some(install), "zstd is not in the list");
        assert_eq!(window.controls().status, "1 ticked");
    }

    #[test]
    fn a_new_check_keeps_the_upgrade_tabs_ticks_whichever_tab_shows() {
        let mut window = window();
        window.set_ticked(&formula("zstd"), true);
        window.open(Tab::Install);
        let packages = packages();
        window.set_list(&packages, &relations(&packages));
        window.open(Tab::Upgrade);
        assert_eq!(keys(&window), Some(vec![formula("zstd")]));
    }

    #[test]
    fn install_asks_with_an_install_request_of_the_install_tabs_ticks() {
        let mut window = found();
        assert_eq!(
            window.controls().buttons,
            [(Button::SelectNone, false), (Button::Install, false)]
        );
        window.set_ticked(&formula("go"), true);
        window.set_ticked(&cask("firefox"), true);
        assert_eq!(
            window.controls().buttons,
            [(Button::SelectNone, true), (Button::Install, true)]
        );
        let expected =
            Request::new(Verb::Install, [formula("go"), cask("firefox")]).expect("a request");
        assert_eq!(window.ask(), Some(expected.clone()));
        assert_eq!(window.phase(), &Phase::Planning(expected));
    }

    #[test]
    fn select_none_clears_the_ticks_of_the_tab_showing_only() {
        let mut window = found();
        window.set_ticked(&formula("go"), true);
        window.open(Tab::Upgrade);
        window.set_ticked(&formula("zstd"), true);
        window.open(Tab::Install);
        window.select_none();
        assert_eq!(keys(&window), None);
        window.open(Tab::Upgrade);
        assert_eq!(keys(&window), Some(vec![formula("zstd")]));
        window.select_none();
        assert_eq!(keys(&window), None);
    }

    #[test]
    fn the_install_tab_has_no_select_all() {
        let mut window = found();
        window.select_all();
        assert_eq!(keys(&window), None);
        let buttons: Vec<_> = window
            .controls()
            .buttons
            .into_iter()
            .map(|(button, _)| button)
            .collect();
        assert_eq!(buttons, [Button::SelectNone, Button::Install]);
        window.open(Tab::Upgrade);
        assert_eq!(keys(&window), None, "nor the Upgrade tab's");
    }

    /// A window whose Install tab has asked about `keys` and heard
    /// `result`.
    fn asked_to_install(keys: &[Key], result: Result<Vec<String>, String>) -> Window {
        let mut window = found();
        for key in keys {
            window.set_ticked(key, true);
        }
        let request = window.ask().expect("something is ticked");
        window.planned(&Plan { request, result });
        window
    }

    #[test]
    fn an_installs_phases_say_install() {
        let mut window = found();
        window.set_ticked(&formula("go"), true);
        let request = window.ask().expect("a request");
        let planning = window.controls();
        assert_eq!(planning.status, "Asking Homebrew what it would install…");
        assert!(planning.spinner && planning.list && !planning.ticks);
        assert_eq!(
            planning.buttons,
            [(Button::SelectNone, false), (Button::Install, false)]
        );
        window.planned(&Plan {
            request: request.clone(),
            result: Ok(vec!["\n".to_owned()]),
        });
        let confirmation = window.confirmation().expect("the box shows");
        assert_eq!(confirmation.message, "Install with Homebrew?");
        assert_eq!(confirmation.yes, "Install");
        assert_eq!(confirmation.plan, "Homebrew listed nothing to install.");
        assert_eq!(window.controls().status, "1 ticked");
        window.confirm();
        assert_eq!(window.controls().status, "Installing…");
        assert_eq!(
            window.quit_question().as_deref(),
            Some("Stop the install and quit?")
        );
        window.ran(&Ran {
            request,
            runs: vec![(Kind::Formula, Ended::Finished)],
        });
        assert_eq!(window.controls().status, "Install finished");
        assert_eq!(window.quit_question(), None);
    }

    #[test]
    fn the_upgrade_box_and_quit_say_upgrade() {
        let mut window = asked(&[formula("zstd")], Ok(vec![]));
        let confirmation = window.confirmation().expect("the box shows");
        assert_eq!(confirmation.yes, "Upgrade");
        assert_eq!(window.quit_question(), None);
        window.confirm();
        assert_eq!(
            window.quit_question().as_deref(),
            Some("Stop the upgrade and quit?")
        );
    }

    #[test]
    fn the_install_box_names_up_to_three_ticked_packages() {
        let informative = |keys: &[Key]| {
            asked_to_install(keys, Ok(vec!["==> Would install\n".to_owned()]))
                .confirmation()
                .expect("the box shows")
                .informative
        };
        let rest = "Homebrew would do what is listed below, which can include packages the \
                    ticked ones need and upgrades of installed packages. Brew Manager does not \
                    uninstall: to remove a package, run brew uninstall in Terminal.";
        assert_eq!(
            informative(&[formula("go")]),
            format!("You ticked go. {rest}")
        );
        assert_eq!(
            informative(&[formula("go"), formula("arrayfire"), cask("firefox")]),
            format!("You ticked arrayfire, go, firefox. {rest}")
        );
        let five = [
            formula("go"),
            formula("arrayfire"),
            cask("firefox"),
            cask("firefox@nightly"),
            cask("firefly-shimmer"),
        ];
        assert_eq!(
            informative(&five),
            format!("You ticked arrayfire, go, firefly-shimmer and 2 more. {rest}")
        );
    }

    #[test]
    fn when_an_install_ends_its_text_is_searched_again() {
        let mut window = asked_to_install(&[formula("go")], Ok(vec![]));
        let request = window.confirm().expect("the box was showing");
        let ran = Ran {
            request,
            runs: vec![(Kind::Formula, Ended::Finished)],
        };
        assert_eq!(window.ran(&ran), Some(query("fire")));
        assert_eq!(window.ran(&ran), None, "once");
        window.done();
        assert_eq!(window.tab(), Tab::Install, "Done brings back the tab");
        assert_eq!(window.controls().status, "Searching Homebrew for “fire”…");
        assert_eq!(
            keys(&window),
            Some(vec![formula("go")]),
            "the ticks stay until the answer"
        );
        let mut results = fire_results();
        for package in &mut results.formulae.packages {
            package.installed |= package.name == "go";
        }
        window.searched(&answer("fire", results));
        assert_eq!(keys(&window), None);
        assert_eq!(
            window.found_row(&Found::Package(formula("go"))).title,
            "go (installed)"
        );
    }

    #[test]
    fn an_upgrade_or_an_install_quit_during_searches_nothing_again() {
        let mut window = found();
        window.open(Tab::Upgrade);
        window.set_ticked(&formula("zstd"), true);
        let request = window.ask().expect("a request");
        window.planned(&Plan {
            request,
            result: Ok(vec![]),
        });
        let request = window.confirm().expect("the box was showing");
        let ran = Ran {
            request,
            runs: vec![(Kind::Formula, Ended::Finished)],
        };
        assert_eq!(window.ran(&ran), None, "an upgrade");
        let mut window = asked_to_install(&[formula("go")], Ok(vec![]));
        let request = window.confirm().expect("the box was showing");
        assert_eq!(window.stop_and_quit(), Quit::AfterRun { stop: true });
        let ran = Ran {
            request,
            runs: vec![(Kind::Formula, Ended::Stopped)],
        };
        assert_eq!(window.ran(&ran), None, "Stop and Quit");
    }
}
