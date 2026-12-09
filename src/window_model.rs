// =============================================================================
// brew-manager — macOS menu bar status for outdated Homebrew packages
//
// Copyright (c) 2026 Rob Tomlin
//
// Licensed under the MIT License. See LICENSE file in the project root for
// full license information.
// =============================================================================

//! The upgrade window as data: the tree of outdated packages with their
//! relations and tick boxes, the phases from ticking to an upgrade's end,
//! every text and button the window shows, and what Quit does while an
//! upgrade runs. `src/app/window.rs` draws it and sends the worker what it
//! asks for.

use crate::alerts::NAMES_SHOWN;
use crate::brew::{Kind, Package};
use crate::menu_model::version_shown;
use crate::relations::{Key, Relations};
use crate::request::{Ended, Plan, Ran, Request, Verb};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

/// The most lines of an upgrade's output the window keeps: the last ones.
pub const OUTPUT_LINES: usize = 10_000;

/// The chicken box's plan when brew's dry-runs printed nothing on stdout.
pub const NOTHING_LISTED: &str = "Homebrew listed nothing to upgrade.";

/// What Quit asks while an upgrade runs.
pub const QUIT_QUESTION: &str = "Stop the upgrade and quit?";

/// What the question about Quit says under it.
pub const QUIT_INFORMATIVE: &str =
    "Homebrew stops as it does on Control-C in Terminal, and Brew Manager quits once it has.";

/// The button that answers yes to the question about Quit.
pub const QUIT_YES: &str = "Stop and Quit";

/// What Stop and Quit does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Quit {
    /// Quit now: no upgrade runs.
    Now,
    /// Quit once the upgrade has ended; `stop` says whether the worker is
    /// still to be told to stop it, as [`Window::stop`] says.
    AfterUpgrade { stop: bool },
}

/// A row of the tree.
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

/// What a row shows.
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
    /// No tick box: a group, a section or a note.
    None,
    /// No tick box, as brew does not upgrade a pinned package; the title
    /// says "(pinned)".
    Pinned,
    /// A tick box, ticked or not.
    Box(bool),
}

/// Where the window is, from ticking to a run's end.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Phase {
    /// The tree takes ticks. `notice` says why the last plan failed, if it
    /// did.
    Browsing { notice: Option<String> },
    /// The worker is asking Homebrew what upgrading `request` would do.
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
    /// "Upgrade…": asks Homebrew what it would do, for the chicken box.
    Upgrade,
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
            Self::Stop => "Stop",
            Self::Done => "Done",
        }
    }
}

/// What the window shows around the tree or the output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Controls {
    /// The text along the foot.
    pub status: String,
    pub spinner: bool,
    /// Whether the tree shows; otherwise the upgrade's output does.
    pub tree: bool,
    /// Whether the tick boxes take clicks.
    pub ticks: bool,
    /// The buttons shown, in order, each with whether it takes clicks.
    pub buttons: Vec<(Button, bool)>,
}

/// The chicken box.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Confirmation {
    pub message: String,
    pub informative: String,
    /// What Homebrew said it would do, as brew printed it, or, when it
    /// printed nothing, [`NOTHING_LISTED`].
    pub plan: String,
}

/// The window's state.
#[derive(Debug, Clone)]
pub struct Window {
    /// The outdated packages of the last good check, by kind, then name.
    packages: BTreeMap<Key, Package>,
    relations: Result<Relations, String>,
    /// Ticked packages: always ones in `packages`, never pinned.
    ticked: BTreeSet<Key>,
    phase: Phase,
    /// The last [`OUTPUT_LINES`] lines of the running or last upgrade.
    output: VecDeque<String>,
    /// Whether Stop and Quit was chosen during the upgrade.
    quitting: bool,
}

impl Default for Window {
    fn default() -> Self {
        Self {
            packages: BTreeMap::new(),
            relations: Ok(Relations::default()),
            ticked: BTreeSet::new(),
            phase: Phase::Browsing { notice: None },
            output: VecDeque::new(),
            quitting: false,
        }
    }
}

impl Window {
    /// A new check's list: it replaces the tree. Ticks stay on packages
    /// still outdated and not pinned.
    pub fn set_list(&mut self, packages: &[Package], relations: &Result<Relations, String>) {
        self.packages = packages
            .iter()
            .map(|package| (Key::of(package), package.clone()))
            .collect();
        self.relations = relations.clone();
        self.ticked = self
            .ticked
            .iter()
            .filter(|key| self.tickable(key))
            .cloned()
            .collect();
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
                let relations = match &self.relations {
                    Ok(relations) => relations,
                    Err(_) if *offers == Offers::Both => return vec![Node::Unknown(key.clone())],
                    Err(_) => return Vec::new(),
                };
                let needs = matches!(offers, Offers::Both | Offers::Needs)
                    && !relations.needs(key).is_empty();
                let used_by = matches!(offers, Offers::Both | Offers::UsedBy)
                    && !relations.used_by(key).is_empty();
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
            Node::Group(kind) => {
                let plural = match kind {
                    Kind::Formula => "Formulae",
                    Kind::Cask => "Casks",
                };
                titled(format!("{plural} ({})", self.of_kind(*kind).count()))
            }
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
                None => titled(key.name.clone()),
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

    /// Ticks or unticks `key`, everywhere it shows. Does nothing outside
    /// browsing, or for a package that is pinned or not in the list. Like
    /// every change of the ticks, it clears the reason a plan failed.
    pub fn set_ticked(&mut self, key: &Key, ticked: bool) {
        if !self.browsing() || !self.tickable(key) {
            return;
        }
        if ticked {
            self.ticked.insert(key.clone());
        } else {
            self.ticked.remove(key);
        }
        self.phase = Phase::Browsing { notice: None };
    }

    /// Ticks every package that is not pinned, while browsing.
    pub fn select_all(&mut self) {
        if self.browsing() {
            self.ticked = self
                .packages
                .iter()
                .filter(|(_, package)| !package.pinned)
                .map(|(key, _)| key.clone())
                .collect();
            self.phase = Phase::Browsing { notice: None };
        }
    }

    /// Clears every tick, while browsing.
    pub fn select_none(&mut self) {
        if self.browsing() {
            self.ticked.clear();
            self.phase = Phase::Browsing { notice: None };
        }
    }

    /// The request the ticks make, if anything is ticked.
    pub fn request(&self) -> Option<Request> {
        Request::new(Verb::Upgrade, self.ticked.iter().cloned()).ok()
    }

    pub fn phase(&self) -> &Phase {
        &self.phase
    }

    /// Upgrade… was chosen: while browsing with something ticked, the
    /// window waits for the plan of the request it returns, which the worker
    /// is to be sent.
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

    /// The chicken box's texts, while it shows.
    pub fn confirmation(&self) -> Option<Confirmation> {
        let Phase::Confirming { request, plan } = &self.phase else {
            return None;
        };
        Some(Confirmation {
            message: "Upgrade with Homebrew?".to_owned(),
            informative: format!(
                "You ticked {}. Homebrew would do what is listed below, which can include \
                 packages the ticked ones need and packages that use them. An upgrade cannot \
                 be undone.",
                names(request)
            ),
            plan: if plan.is_empty() {
                NOTHING_LISTED.to_owned()
            } else {
                plan.clone()
            },
        })
    }

    /// Upgrade in the chicken box: the upgrade of the request it returns,
    /// which the worker is to be sent, starts.
    pub fn confirm(&mut self) -> Option<Request> {
        let Phase::Confirming { request, .. } = &self.phase else {
            return None;
        };
        let request = request.clone();
        self.output.clear();
        self.phase = Phase::Running {
            request: request.clone(),
            stopping: false,
        };
        Some(request)
    }

    /// Cancel in the chicken box: back to the tree, ticks as they were.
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

    /// The run ended.
    pub fn ran(&mut self, ran: &Ran) {
        if matches!(self.phase, Phase::Running { .. }) {
            self.phase = Phase::Finished(ran.clone());
        }
    }

    /// Done after a run: back to the tree. The ticks stay until the check
    /// after the run gives its list.
    pub fn done(&mut self) {
        if matches!(self.phase, Phase::Finished(_)) {
            self.phase = Phase::Browsing { notice: None };
        }
    }

    /// Whether Quit asks first: it does while an upgrade or install runs.
    pub fn quit_asks(&self) -> bool {
        matches!(self.phase, Phase::Running { .. })
    }

    /// Stop and Quit was chosen: the app quits now if no upgrade runs, and
    /// otherwise once the upgrade has ended.
    pub fn stop_and_quit(&mut self) -> Quit {
        if !self.quit_asks() {
            return Quit::Now;
        }
        self.quitting = true;
        Quit::AfterUpgrade { stop: self.stop() }
    }

    /// Whether the app quits once the upgrade has ended: Stop and Quit was
    /// chosen during it.
    pub fn quitting(&self) -> bool {
        self.quitting
    }

    /// What shows around the tree or the output.
    pub fn controls(&self) -> Controls {
        let ticked = !self.ticked.is_empty();
        let ticked_text = format!("{} ticked", self.ticked.len());
        let any = self.packages.values().any(|package| !package.pinned);
        let locked = vec![
            (Button::SelectAll, false),
            (Button::SelectNone, false),
            (Button::Upgrade, false),
        ];
        match &self.phase {
            Phase::Browsing { notice } => Controls {
                status: notice.clone().unwrap_or(ticked_text),
                spinner: false,
                tree: true,
                ticks: true,
                buttons: vec![
                    (Button::SelectAll, any),
                    (Button::SelectNone, ticked),
                    (Button::Upgrade, ticked),
                ],
            },
            Phase::Planning(_) => Controls {
                status: "Asking Homebrew what it would upgrade…".to_owned(),
                spinner: true,
                tree: true,
                ticks: false,
                buttons: locked,
            },
            Phase::Confirming { .. } => Controls {
                status: ticked_text,
                spinner: false,
                tree: true,
                ticks: false,
                buttons: locked,
            },
            Phase::Running { stopping, .. } => Controls {
                status: if *stopping {
                    "Stopping…"
                } else {
                    "Upgrading…"
                }
                .to_owned(),
                spinner: true,
                tree: false,
                ticks: false,
                buttons: vec![(Button::Stop, !stopping)],
            },
            Phase::Finished(ran) => Controls {
                status: finish_text(ran),
                spinner: false,
                tree: false,
                ticks: false,
                buttons: vec![(Button::Done, true)],
            },
        }
    }

    fn browsing(&self) -> bool {
        matches!(self.phase, Phase::Browsing { .. })
    }

    /// Whether `key` can be ticked: it is in the list and not pinned.
    fn tickable(&self, key: &Key) -> bool {
        self.packages
            .get(key)
            .is_some_and(|package| !package.pinned)
    }

    /// The packages of `kind`, by name.
    fn of_kind(&self, kind: Kind) -> impl Iterator<Item = &Key> {
        self.packages.keys().filter(move |key| key.kind == kind)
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
    }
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
        assert!(planning.spinner && planning.tree && !planning.ticks);
        assert!(planning.buttons.iter().all(|(_, enabled)| !enabled));
        let request = window.request().expect("a request");
        window.planned(&Plan {
            request,
            result: Ok(vec![]),
        });
        let confirming = window.controls();
        assert_eq!(confirming.status, "1 ticked");
        assert!(!confirming.spinner && confirming.tree && !confirming.ticks);
        assert!(confirming.buttons.iter().all(|(_, enabled)| !enabled));
        window.confirm();
        let upgrading = window.controls();
        assert_eq!(upgrading.status, "Upgrading…");
        assert!(upgrading.spinner && !upgrading.tree && !upgrading.ticks);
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
        assert!(!finished.spinner && !finished.tree);
        assert_eq!(finished.buttons, [(Button::Done, true)]);
    }

    #[test]
    fn each_button_has_its_title() {
        let titles = [
            Button::SelectAll,
            Button::SelectNone,
            Button::Upgrade,
            Button::Stop,
            Button::Done,
        ]
        .map(Button::title);
        assert_eq!(
            titles,
            ["Select All", "Select None", "Upgrade…", "Stop", "Done"]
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
        assert_eq!(window.stop_and_quit(), Quit::AfterUpgrade { stop: true });
        assert!(window.quitting());
        assert_eq!(window.controls().status, "Stopping…");
        assert_eq!(window.stop_and_quit(), Quit::AfterUpgrade { stop: false });
        let mut window = upgrading();
        assert!(window.stop(), "Stop came first");
        assert_eq!(window.stop_and_quit(), Quit::AfterUpgrade { stop: false });
        assert!(window.quitting());
    }

    #[test]
    fn an_upgrade_starts_with_no_output() {
        let mut window = asked(&[formula("zstd")], Ok(vec![]));
        window.output_line("from before");
        window.confirm();
        assert_eq!(window.output().count(), 0);
    }
}
