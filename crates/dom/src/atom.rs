//! Names that occur over and over, such as those of elements, attributes and classes.
//! Each is stored once and compared by number.

use std::collections::HashMap;
use std::fmt;
use std::sync::{OnceLock, RwLock};

/// A name. Two atoms are equal exactly if their text is.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Atom(u32);

struct Table {
    numbers: HashMap<&'static str, u32>,
    /// Names that are not known in advance.
    others: Vec<&'static str>,
}

fn table() -> &'static RwLock<Table> {
    static TABLE: OnceLock<RwLock<Table>> = OnceLock::new();
    TABLE.get_or_init(|| {
        let numbers = KNOWN.iter().enumerate().map(|(i, s)| (*s, i as u32)).collect();
        RwLock::new(Table { numbers, others: Vec::new() })
    })
}

impl Atom {
    pub fn new(s: &str) -> Atom {
        if let Some(a) = Atom::find(s) {
            return a;
        }
        let mut t = table().write().unwrap_or_else(|e| e.into_inner());
        if let Some(&n) = t.numbers.get(s) {
            return Atom(n);
        }
        // Lives as long as the program; pages use a limited number of names.
        let kept: &'static str = Box::leak(s.into());
        let n = (KNOWN.len() + t.others.len()) as u32;
        t.others.push(kept);
        t.numbers.insert(kept, n);
        Atom(n)
    }

    /// The atom of a name if there is one. Otherwise nothing can be called that.
    pub fn find(s: &str) -> Option<Atom> {
        table().read().unwrap_or_else(|e| e.into_inner()).numbers.get(s).map(|n| Atom(*n))
    }

    pub fn as_str(self) -> &'static str {
        match KNOWN.get(self.0 as usize) {
            Some(s) => s,
            None => table().read().unwrap_or_else(|e| e.into_inner()).others[self.0 as usize - KNOWN.len()],
        }
    }
}

impl fmt::Debug for Atom {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{:?}", self.as_str())
    }
}

impl fmt::Display for Atom {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl From<&str> for Atom {
    fn from(s: &str) -> Atom {
        Atom::new(s)
    }
}

impl PartialEq<str> for Atom {
    fn eq(&self, s: &str) -> bool {
        self.as_str() == s
    }
}
impl PartialEq<&str> for Atom {
    fn eq(&self, s: &&str) -> bool {
        self.as_str() == *s
    }
}

macro_rules! known {
    ($($name:ident $text:literal)*) => {
        const KNOWN: &[&str] = &[$($text),*];
        #[allow(non_camel_case_types, clippy::upper_case_acronyms)]
        #[repr(u32)]
        enum Number { $($name),* }
        /// Atoms known in advance, usable in patterns.
        pub mod names {
            use super::{Atom, Number};
            $(pub const $name: Atom = Atom(Number::$name as u32);)*
        }
    };
}

known! {
    EMPTY "" ANY "*"
    // Elements.
    A "a" ABBR "abbr" ADDRESS "address" AREA "area" ARTICLE "article" ASIDE "aside" AUDIO "audio" B "b" BASE "base"
    BDI "bdi" BDO "bdo" BLOCKQUOTE "blockquote" BODY "body" BR "br" BUTTON "button" CANVAS "canvas" CAPTION "caption"
    CITE "cite" CODE "code" COL "col" COLGROUP "colgroup" DATA "data" DATALIST "datalist" DD "dd" DEL "del"
    DETAILS "details" DFN "dfn" DIALOG "dialog" DIV "div" DL "dl" DT "dt" EM "em" EMBED "embed" FIELDSET "fieldset"
    FIGCAPTION "figcaption" FIGURE "figure" FOOTER "footer" FORM "form" H1 "h1" H2 "h2" H3 "h3" H4 "h4" H5 "h5"
    H6 "h6" HEAD "head" HEADER "header" HGROUP "hgroup" HR "hr" HTML "html" I "i" IFRAME "iframe" IMG "img"
    INPUT "input" INS "ins" KBD "kbd" LABEL "label" LEGEND "legend" LI "li" LINK "link" MAIN "main" MAP "map"
    MARK "mark" MATH "math" MENU "menu" META "meta" METER "meter" NAV "nav" NOSCRIPT "noscript" OBJECT "object"
    OL "ol" OPTGROUP "optgroup" OPTION "option" OUTPUT "output" P "p" PARAM "param" PICTURE "picture" PRE "pre"
    PROGRESS "progress" Q "q" RP "rp" RT "rt" RUBY "ruby" S "s" SAMP "samp" SCRIPT "script" SEARCH "search"
    SECTION "section" SELECT "select" SLOT "slot" SMALL "small" SOURCE "source" SPAN "span" STRONG "strong"
    STYLE "style" SUB "sub" SUMMARY "summary" SUP "sup" SVG "svg" TABLE "table" TBODY "tbody" TD "td"
    TEMPLATE "template" TEXTAREA "textarea" TFOOT "tfoot" TH "th" THEAD "thead" TIME "time" TITLE "title" TR "tr"
    TRACK "track" U "u" UL "ul" VAR "var" VIDEO "video" WBR "wbr"
    // Elements of SVG.
    CIRCLE "circle" CLIP_PATH_EL "clipPath" DEFS "defs" DESC "desc" ELLIPSE "ellipse" FOREIGN_OBJECT "foreignObject"
    G "g" IMAGE "image" LINE "line" LINEAR_GRADIENT "linearGradient" MARKER "marker" MASK "mask" PATH "path"
    PATTERN "pattern" POLYGON "polygon" POLYLINE "polyline" RADIAL_GRADIENT "radialGradient" RECT "rect" STOP "stop"
    SYMBOL "symbol" TEXT "text" TSPAN "tspan" USE "use" TEXT_PATH "textPath" FILTER "filter"
    // Attributes.
    ACCEPT "accept" ACCESSKEY "accesskey" ACTION "action" ALT "alt" ARIA_LABEL "aria-label" ASYNC "async"
    AUTOCOMPLETE "autocomplete" AUTOFOCUS "autofocus" AUTOPLAY "autoplay" CHARSET "charset" CHECKED "checked"
    CLASS "class" COLS "cols" COLSPAN "colspan" CONTENT "content" CONTENTEDITABLE "contenteditable"
    CONTROLS "controls" CX "cx" CY "cy" D "d" DATETIME "datetime" DEFAULT "default" DEFER "defer" DIR "dir"
    DIRNAME "dirname" DISABLED "disabled" DOWNLOAD "download" DRAGGABLE "draggable" DX "dx" DY "dy"
    ENTERKEYHINT "enterkeyhint" ENCTYPE "enctype" FILL "fill" FOR "for" FX "fx" FY "fy" FR "fr"
    GRADIENT_TRANSFORM "gradientTransform" GRADIENT_UNITS "gradientUnits" HEADERS "headers" HEIGHT "height"
    HIDDEN "hidden" HIGH "high" HREF "href" HREFLANG "hreflang" HTTP_EQUIV "http-equiv" ID "id" INERT "inert"
    INPUTMODE "inputmode" INTEGRITY "integrity" IS "is" ISMAP "ismap" KIND "kind" LANG "lang" LIST "list"
    LOADING "loading" LOOP "loop" LOW "low" MARKER_END "marker-end" MARKER_HEIGHT "markerHeight"
    MARKER_MID "marker-mid" MARKER_START "marker-start" MARKER_UNITS "markerUnits" MARKER_WIDTH "markerWidth"
    MAX "max" MAXLENGTH "maxlength" MEDIA "media" METHOD "method" MIN "min" MINLENGTH "minlength"
    MULTIPLE "multiple" MUTED "muted" NAME "name" NOMODULE "nomodule" NOVALIDATE "novalidate" OFFSET "offset"
    OPEN "open" OPTIMUM "optimum" OPACITY "opacity" ORIENT "orient" PATH_LENGTH "pathLength"
    PATTERN_CONTENT_UNITS "patternContentUnits" PATTERN_TRANSFORM "patternTransform" PATTERN_UNITS "patternUnits"
    PLACEHOLDER "placeholder" PLAYSINLINE "playsinline" POINTS "points" POPOVER "popover"
    POPOVERTARGET "popovertarget" POPOVERTARGETACTION "popovertargetaction" POSTER "poster" PRELOAD "preload"
    PRESERVE_ASPECT_RATIO "preserveAspectRatio" R "r" READONLY "readonly" REF_X "refX" REF_Y "refY" REL "rel"
    REQUIRED "required" REVERSED "reversed" ROLE "role" ROWS "rows" ROWSPAN "rowspan" RX "rx" RY "ry" SCOPE "scope"
    SELECTED "selected" SHAPE "shape" SIZE "size" SIZES "sizes" SPELLCHECK "spellcheck" SRC "src" SRCDOC "srcdoc"
    SRCSET "srcset" START "start" STEP "step" SPREAD_METHOD "spreadMethod" STROKE "stroke" STOP_COLOR "stop-color"
    STOP_OPACITY "stop-opacity" START_OFFSET "startOffset" STROKE_WIDTH "stroke-width" TABINDEX "tabindex"
    TARGET "target" TRANSFORM "transform" TRANSLATE "translate" TYPE "type" USEMAP "usemap" VALUE "value"
    VIEW_BOX "viewBox" WIDTH "width" WRAP "wrap" X "x" X1 "x1" X2 "x2" XMLNS "xmlns" Y "y" Y1 "y1" Y2 "y2"
    CLIP_PATH_UNITS "clipPathUnits" MASK_UNITS "maskUnits" MASK_CONTENT_UNITS "maskContentUnits"
    // Types of inputs and other values.
    CHECKBOX "checkbox" RADIO "radio" RANGE "range" NUMBER "number" PASSWORD "password" EMAIL "email" URL "url"
    TEL "tel" DATE "date" COLOR "color" FILE "file" SUBMIT "submit" RESET "reset" MONTH "month" WEEK "week"
    DATETIME_LOCAL "datetime-local"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atoms() {
        assert_eq!(Atom::new("div"), names::DIV);
        assert_eq!(names::USE.as_str(), "use");
        let a = Atom::new("some-class");
        assert_eq!((a.as_str(), Atom::new("some-class") == a, Atom::find("never seen")), ("some-class", true, None));
        // No name may be listed twice.
        let mut all = KNOWN.to_vec();
        all.sort();
        all.dedup();
        assert_eq!(all.len(), KNOWN.len());
    }
}
