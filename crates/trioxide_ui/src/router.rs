//! SvelteKit's client-side routing.

use std::{cell::RefCell, rc::Rc};

use crate::{
    Data, Slot, Target, dom,
    dom::{Text, element, inside, read},
    number_to_string,
    state::{Scope, flush},
};

/// The page shown for errors, as in SvelteKit's default `+error.svelte`.
pub const ERROR_PAGE: usize = usize::MAX;

/// A part of a route's path.
#[derive(Debug, Clone, Copy)]
pub enum Segment {
    /// `todos`.
    Static(&'static str),
    /// `[id]`.
    Param,
}

/// What `error(status, message)` throws.
#[derive(Debug, Clone)]
pub struct HttpError {
    /// The HTTP status.
    pub status: f64,
    /// The message shown.
    pub message: String,
}

/// Shows a component of an app. The last argument shows what is inside a layout.
pub type Mount<D> = fn(&Rc<App<D>>, usize, Target, Children);

/// What a component shows with `{@render children()}`.
pub type Children = Rc<dyn Fn(Target)>;

/// An app's pages, the most specific paths first.
#[derive(Clone, Copy)]
pub struct Routes<D: 'static> {
    /// Each page's path, and the components it is made of: its layouts, then the page.
    pub pages: &'static [(&'static [Segment], &'static [usize])],
    /// The layouts around an error.
    pub error: &'static [usize],
    /// Runs the `load` function of the page at an index.
    pub load: fn(usize, &[String]) -> Result<D, HttpError>,
    /// Shows a component.
    pub mount: Mount<D>,
}

/// The state of a running app.
pub struct App<D: 'static> {
    routes: Routes<D>,
    components: Slot<Chain>,
    data: Slot<Fresh<D>>,
    error: Slot<Fresh<Option<HttpError>>>,
    /// The page shown and its parameters.
    shown: RefCell<Option<(usize, Vec<String>)>>,
}

/// The components shown, outermost first.
#[derive(Clone)]
struct Chain(Vec<usize>);

impl Data for Chain {
    fn same(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}

/// A value each navigation replaces.
#[derive(Clone)]
struct Fresh<T>(T);

impl<T: Clone + 'static> Data for Fresh<T> {
    fn same(&self, _: &Self) -> bool {
        false
    }
}

thread_local! {
    static PATHNAME: Slot<String> = Slot::tracked(String::new());
    static ROUTER: RefCell<Option<Router>> = const { RefCell::new(None) };
}

/// The parts of an [`App`] that don't depend on its data.
#[derive(Clone)]
struct Router {
    navigate: Rc<dyn Fn(&str)>,
    matches: Rc<dyn Fn(&str) -> bool>,
}

/// `page.url.pathname` of `$app/state`.
pub fn pathname() -> String {
    PATHNAME.with(Slot::get)
}

impl<D: Clone + 'static> App<D> {
    /// The page's data, from its `load` function.
    pub fn data(&self) -> D {
        self.data.get().0
    }

    fn matching(&self, path: &str) -> Option<(usize, Vec<String>)> {
        let parts: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
        self.routes
            .pages
            .iter()
            .enumerate()
            .find_map(|(page, (segments, _))| {
                if segments.len() != parts.len() {
                    return None;
                }
                let mut params = Vec::new();
                for (segment, part) in segments.iter().zip(&parts) {
                    let part = decode(part);
                    match segment {
                        Segment::Static(name) if *name == part => {}
                        Segment::Static(_) => return None,
                        Segment::Param => params.push(part),
                    }
                }
                Some((page, params))
            })
    }

    fn navigate(&self, path: &str) {
        PATHNAME.with(|pathname| pathname.set(path.to_string()));
        let matched = self.matching(path);
        if matched.is_some() && *self.shown.borrow() == matched {
            return;
        }
        let loaded = match &matched {
            Some((page, params)) => (self.routes.load)(*page, params),
            None => Err(HttpError {
                status: 404.0,
                message: "Not Found".into(),
            }),
        };
        match (loaded, &matched) {
            (Ok(data), Some((page, _))) => {
                self.data.set(Fresh(data));
                self.components
                    .set(Chain(self.routes.pages[*page].1.to_vec()));
                self.shown.replace(matched);
            }
            (Err(error), _) => {
                self.error.set(Fresh(Some(error)));
                let mut components = self.routes.error.to_vec();
                components.push(ERROR_PAGE);
                self.components.set(Chain(components));
                self.shown.replace(None);
            }
            (Ok(_), None) => unreachable!("nothing was loaded"),
        }
    }

    /// Shows the component at `level` of the page's, with the rest inside it.
    fn show(self: &Rc<Self>, level: usize, at: Target) {
        let (keys, app) = (self.clone(), self.clone());
        crate::switch(
            at,
            move || keys.components.with(|chain| chain.0.get(level).copied()),
            move |at, component| match component {
                None => {}
                Some(ERROR_PAGE) => app.show_error(at),
                Some(component) => {
                    let inner = app.clone();
                    let children: Children = Rc::new(move |at| inner.show(level + 1, at));
                    (app.routes.mount)(&app, component, at, children);
                }
            },
        );
    }

    fn show_error(self: &Rc<Self>, at: Target) {
        let field = |read: fn(HttpError) -> String| {
            let app = self.clone();
            move || app.error.get().0.map(read).unwrap_or_default()
        };
        let status = element(at, "h1");
        dom::dynamic_text(
            inside(status),
            field(|error| number_to_string(error.status)),
        );
        dom::text(at, " ");
        let message = element(at, "p");
        dom::dynamic_text(inside(message), field(|error| error.message));
    }
}

/// `decodeURIComponent`, leaving what isn't valid as it is.
fn decode(text: &str) -> String {
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.as_bytes();
    while let [first, tail @ ..] = rest {
        let hex = tail
            .get(..2)
            .filter(|digits| *first == b'%' && digits.iter().all(u8::is_ascii_hexdigit))
            .and_then(|digits| std::str::from_utf8(digits).ok())
            .and_then(|digits| u8::from_str_radix(digits, 16).ok());
        if let Some(byte) = hex {
            bytes.push(byte);
            rest = &tail[2..];
        } else {
            bytes.push(*first);
            rest = tail;
        }
    }
    String::from_utf8(bytes).unwrap_or_else(|_| text.to_string())
}

/// Starts the app at the current location.
pub fn run<D: Clone + 'static>(routes: Routes<D>) {
    let path = read(Text::Pathname);
    let app = Rc::new(App {
        routes,
        components: Slot::tracked(Chain(Vec::new())),
        data: Slot::unset(),
        error: Slot::tracked(Fresh(None)),
        shown: RefCell::default(),
    });
    app.navigate(&path);
    let (navigating, matching) = (app.clone(), app.clone());
    ROUTER.set(Some(Router {
        navigate: Rc::new(move |path| navigating.navigate(path)),
        matches: Rc::new(move |path| matching.matching(path).is_some()),
    }));
    // The app never ends.
    std::mem::forget(Scope::enter(|| app.show(0, Target::root())));
    flush();
}

fn router() -> Option<Router> {
    ROUTER.with_borrow(Clone::clone)
}

/// Called by the host for an event.
#[unsafe(no_mangle)]
extern "C" fn dispatch(handler: u32) {
    dom::dispatch(handler);
    flush();
}

/// Called by the host when the location has changed.
#[unsafe(no_mangle)]
extern "C" fn navigate() {
    if let Some(router) = router() {
        (router.navigate)(&read(Text::Pathname));
        flush();
    }
}

/// Called by the host: whether the app has a page for a link.
#[unsafe(no_mangle)]
extern "C" fn matches() -> u32 {
    let path = read(Text::Link);
    router().map_or(0, |router| u32::from((router.matches)(&path)))
}

#[cfg(test)]
mod tests {
    use super::decode;

    #[test]
    fn parameters_are_decoded() {
        assert_eq!(decode("a%20b%C3%A9"), "a bé");
        assert_eq!(decode("100%"), "100%");
        assert_eq!(decode("%ff%+1"), "%ff%+1");
    }
}
