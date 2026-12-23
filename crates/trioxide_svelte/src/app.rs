//! The app as `read.mjs` describes it.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    process::Command,
};

use serde::Deserialize;
use trioxide_common::Span;

const READ: &str = include_str!("read.mjs");

/// A SvelteKit app's files.
#[derive(Debug, Clone, Deserialize)]
pub struct App {
    /// `src/app.html`.
    pub template: String,
    /// The pages.
    pub routes: Vec<Route>,
    /// `+layout.ts` files. They can only set options.
    pub layout_options: Vec<PathBuf>,
    /// Every component reachable from a route.
    pub components: Vec<Component>,
    /// The TypeScript modules components import, and those with a `load` function.
    pub modules: Vec<PathBuf>,
    /// What can't be compiled, or isn't valid.
    pub problems: Vec<Problem>,
}

/// A page.
#[derive(Debug, Clone, Deserialize)]
pub struct Route {
    /// The directories of its path, such as `[id]`.
    pub segments: Vec<String>,
    /// Its `+page.svelte`.
    pub page: PathBuf,
    /// Its `+page.ts`.
    pub load: Option<PathBuf>,
    /// The layouts around it, outermost first.
    pub layouts: Vec<PathBuf>,
}

/// A problem `read.mjs` found.
#[derive(Debug, Clone, Deserialize)]
pub struct Problem {
    /// Where.
    pub file: PathBuf,
    /// What.
    pub message: String,
    /// Start of the text it is about.
    pub start: u32,
    /// Its end.
    pub end: u32,
}

/// A `.svelte` file.
#[derive(Debug, Clone, Deserialize)]
pub struct Component {
    /// The file.
    pub path: PathBuf,
    /// Its text.
    pub source: String,
    /// The contents of `<script>`.
    pub script: Option<Range>,
    /// The template.
    pub fragment: Fragment,
    /// The compiled styles.
    pub css: String,
    /// The files its imports refer to.
    pub imports: BTreeMap<String, PathBuf>,
}

/// A piece of a component's source.
#[derive(Debug, Clone, Deserialize)]
pub struct Range {
    /// Where it starts.
    pub start: u32,
    /// Where it ends.
    pub end: u32,
    /// The identifier it is, if it is one.
    pub name: Option<String>,
}

impl Range {
    pub(crate) fn span(&self) -> Span {
        Span::new(self.start, self.end)
    }
}

/// Template nodes.
#[derive(Debug, Clone, Deserialize)]
pub struct Fragment {
    /// The nodes.
    pub nodes: Vec<Node>,
}

/// A template node.
#[derive(Debug, Clone, Deserialize)]
pub struct Node {
    /// Where it starts.
    #[serde(default)]
    pub start: u32,
    /// Where it ends.
    #[serde(default)]
    pub end: u32,
    /// What it is.
    #[serde(flatten)]
    pub kind: NodeKind,
}

impl Node {
    pub(crate) fn span(&self) -> Span {
        Span::new(self.start, self.end)
    }
}

/// The kinds of template nodes.
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "type")]
#[expect(missing_docs, reason = "Svelte's names")]
pub enum NodeKind {
    Text {
        data: String,
    },
    Comment,
    ExpressionTag {
        expression: Range,
    },
    RenderTag {
        expression: Range,
    },
    RegularElement {
        name: String,
        /// The class that scopes the component's styles, if any can apply to the element.
        #[serde(default)]
        scope: String,
        attributes: Vec<Attribute>,
        fragment: Fragment,
    },
    Component {
        name: String,
        attributes: Vec<Attribute>,
        fragment: Fragment,
    },
    IfBlock {
        test: Range,
        consequent: Fragment,
        alternate: Option<Fragment>,
    },
    EachBlock {
        expression: Range,
        context: Option<Range>,
        index: Option<String>,
        key: Option<Range>,
        body: Fragment,
        fallback: Option<Fragment>,
    },
    SvelteHead {
        fragment: Fragment,
    },
    TitleElement {
        fragment: Fragment,
    },
    #[serde(other)]
    Other,
}

/// An attribute or directive.
#[derive(Debug, Clone, Deserialize)]
pub struct Attribute {
    /// Where it starts.
    pub start: u32,
    /// Where it ends.
    pub end: u32,
    /// What it is.
    #[serde(flatten)]
    pub kind: AttributeKind,
}

impl Attribute {
    pub(crate) fn span(&self) -> Span {
        Span::new(self.start, self.end)
    }
}

/// The kinds of attributes.
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "type")]
#[expect(missing_docs, reason = "Svelte's names")]
pub enum AttributeKind {
    Attribute {
        name: String,
        value: AttributeValue,
    },
    BindDirective {
        name: String,
        expression: Range,
    },
    ClassDirective {
        name: String,
        expression: Range,
    },
    #[serde(other)]
    Other,
}

/// An attribute's value.
#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum AttributeValue {
    /// Only a name: `true`.
    Flag(bool),
    /// `{expression}`.
    Expression(Box<Node>),
    /// Text with `{expression}`s in it.
    Parts(Vec<Node>),
}

/// Reads the app in `root` with its own Svelte, or says why that failed.
pub fn read(root: &Path) -> Result<App, String> {
    let output = Command::new("node")
        .args(["--input-type=module", "--eval", READ, "--"])
        .arg(root)
        .current_dir(root)
        .output()
        .map_err(|error| format!("could not run node to parse the app: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "could not read the SvelteKit app in {}:\n{}",
            root.display(),
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    serde_json::from_slice(&output.stdout)
        .map_err(|error| format!("unexpected syntax tree from the app's Svelte: {error}"))
}
