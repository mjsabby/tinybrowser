# What is supported

Pages are expected to be valid HTML that uses current features. Whatever the engine does not know, it says on
the console: elements in wrong places, unknown properties and values, and so on. `tb --headless page.html` prints
all of it, which makes it a quick check for your pages.

To find out something at run time, use `CSS.supports()`, `@supports` or `'name' in window` as in other browsers.

- [JavaScript](#javascript) · [HTML](#html) · [CSS](#css) · [Interfaces for scripts](#interfaces-for-scripts)
- [SVG](#svg) · [Canvas](#canvas) · [Text](#text) · [Pictures](#pictures) · [Input](#input) · [Network](#network) ·
  [Limits](#limits)

## JavaScript

ES2025 in strict mode, except for what is listed below, with these additions: `Iterator.concat`, `Array.fromAsync`,
`Math.sumPrecise`, `Error.isError`, `Map.prototype.getOrInsert`, `Uint8Array.fromBase64` and its relatives. That
includes modules with `import()` and top-level `await`, classes with private members, generators, `BigInt`, `Proxy`,
weak references, regular expressions with lookbehind, named groups, `v` flag and inline modifiers, and `Float16Array`.

`Intl` has `NumberFormat`, `DateTimeFormat`, `Collator`, `PluralRules`, `RelativeTimeFormat`, `ListFormat` and
`Segmenter`. Numbers and dates are right for 17 or so languages; words that go beyond that (such as "3 days ago")
are always English.

**Everything is strict**, scripts too. So there is no `with`, no octal `010`, no assignment to undeclared variables,
and `this` is `undefined` in plain functions. Of the libraries that were tried, only `_.template` of lodash needs
more than that.

Left out: `Temporal`, `SharedArrayBuffer`, `Atomics`, WebAssembly, decorators, `using`, resizable buffers
(`maxByteLength` is ignored), `JSON.rawJSON`, `Symbol.species`, `Intl.Locale`, `Intl.DisplayNames`,
`Intl.DurationFormat`, imports other than scripts, texts and emoji sequences in `v` classes (`\q{…}`,
`\p{RGI_Emoji}`), and the oldest leftovers (`escape`, `getYear`, `trimLeft`, …; `substr` exists).

Different from the standard in rare cases:

- `eval` always works like an indirect call: it does not see local variables.
- `arguments.length` cannot be assigned.
- Private methods live in the prototype. `yield*` wraps results again.
- In a destructuring assignment, targets are evaluated after the value has been fetched. Default values that refer
  to later parameters see `undefined` instead of an error, and so does `for (const x of x)`.
- `then()` and `Promise.all()` and its relatives always make plain promises, also for subclasses.
- Functions declared in modules exist when the module runs, so modules that import each other cannot call them
  earlier.

## HTML

The parser accepts valid HTML including left-out end tags, SVG and MathML in HTML (without layout for
MathML). It does not repair pages the way that browsers have agreed on: misnested formatting and content in the wrong
place of a table stay where they were written, with a message on the console.

Elements: everything for text, sections, tables, lists, pictures (`<picture>`, `srcset`, `sizes`), `<canvas>`,
`<svg>`, `<details>`, `<dialog>`, popovers, `<template>`, custom elements, and all form controls with validation.

Left out: `<iframe>`, `<video>`, `<audio>`, `<object>`, shadow DOM, `document.write()` and quirks mode.

## CSS

- **Selectors**: all of level 4 that make sense here, including `:has()`, `:is()`, `:where()`, `:nth-child(… of …)`,
  `:focus-visible`, `:user-invalid`, `:popover-open`, `:open`, `:dir()`, `:lang()`, `::before`, `::after`, `::marker`,
  `::placeholder`, `::selection`, `::backdrop`, `::file-selector-button`, and nesting. Not `:default`, `:in-range`
  and `:out-of-range`.
- **Rules**: `@media`, `@supports`, `@container` (sizes and styles), `@layer`, `@scope`, `@property`,
  `@starting-style`, `@keyframes`, `@font-face`, `@import`. Not `@page`, `@namespace` and `@counter-style`.
- **Values**: variables, `calc()` and all functions for numbers, `attr()` with types, `env()`, colours in all spaces
  with `color-mix()`, relative colours and `light-dark()`, all units including `dvh`, `cqi`, `lh`.
- **Layout**: blocks, inline text, flexbox, grid, tables, `position` including `sticky`, `gap`, `aspect-ratio`,
  `contain`, `content-visibility`, logical properties, `text-wrap: balance`, `field-sizing`.
- **Painting**: gradients, several backgrounds, `border-radius`, shadows, `filter`, `backdrop-filter`, `clip-path`,
  `mask`, blend modes, 2D transforms.
- **Motion**: transitions (also of `display`) and animations, with `linear()` and `steps()`, and from scripts.

Left out: floats, columns, `subgrid`, vertical writing, 3D transforms, anchor positioning, scroll snap, animations
driven by scrolling, view transitions, `offset-path`, `border-image`, `zoom`, `::first-letter` and `::first-line`,
`hyphens: auto`, pictures as pointers.

Different from Chromium: `text-wrap: pretty` is like `auto`, `animation-composition` always replaces, percentages for
heights of table rows are ignored, `<col>` has no background, scrollbars lie above the content. Smaller differences
are listed in [`computed-differences.txt`](../crates/css/tests/computed-differences.txt) and in the `.diff` files of
the tests.

## Interfaces for scripts

- **Documents**: DOM with ranges, selections, tree walkers, mutation observers, `innerHTML`, `DOMParser`, custom
  elements; `ResizeObserver`, `IntersectionObserver`; geometry (`getBoundingClientRect`, `elementFromPoint`, …)
- **Styles**: `getComputedStyle`, `element.style`, style sheets with their rules, `adoptedStyleSheets`, `matchMedia`,
  `element.animate()`, `FontFace`, `CSS.supports()`
- **Data**: `fetch` with streams that can be read, `XMLHttpRequest`, `EventSource`, `Blob`, `File`, `FileReader`,
  `FormData`, `URL`, `URLSearchParams`, `TextEncoder`, `TextDecoder`, `structuredClone`, `BroadcastChannel`,
  `MessageChannel`, `localStorage`, `sessionStorage`
- **Time**: timers, `requestAnimationFrame`, `requestIdleCallback`, `performance`
- **The rest**: history and navigation inside of the page, clipboard, `crypto.getRandomValues()` and `randomUUID()`
- **The application**: `host`, see [Embedding](EMBEDDING.md#data)

Left out: `Worker`, `WebSocket`, `IndexedDB`, WebGL, WebGPU, `crypto.subtle`, writable streams, shadow DOM. Do heavy
work in your application instead of a worker: functions made with `bind_async` give scripts a promise.

Different from other browsers:

- `alert()`, `confirm()` and `prompt()` do not wait; the last two return `false` and `null`.
- Requests to other servers are not restricted, `XMLHttpRequest` is always asynchronous, and cookies are forgotten
  with the page.
- `querySelectorAll()` and `input.files` return arrays. Live collections are new objects each time.
- Values from `element.style` are in their normal form (`0px` for `0`, for example).
- Named controls of a form are found by their current name only, not by former ones.

## SVG

Shapes, paths, text, gradients, patterns, markers, masks, clip paths, `<use>`, `<symbol>`, nested `<svg>`, styles and
events, both in HTML and as pictures. Left out: filter elements (the CSS property `filter` works), `<foreignObject>`,
text along a path, and SMIL animations.

## Canvas

All of the 2D context: paths, `Path2D`, text, gradients, patterns, pictures, shadows, filters, blend modes,
`getImageData`, `OffscreenCanvas`, `toBlob` and `toDataURL` as PNG or JPEG. There is no WebGL.

## Text

Fonts from the system and from `@font-face`: TrueType, OpenType with CFF outlines, WOFF, WOFF2, variable fonts, colour
fonts (COLR, bitmaps, SVG). Text is shaped with ligatures, kerning and marks, in both directions, and broken into
lines as Unicode says, for Latin, Greek, Cyrillic, Hebrew, Arabic, Chinese, Japanese, Korean, Thai and others.

Left out: reordering for Indic scripts, Khmer, Myanmar and Tibetan; line breaks inside of phrases in Thai, Lao, Khmer
and Myanmar; hinting; the configuration of fontconfig.

## Pictures

PNG, JPEG (also progressive), GIF, WebP and SVG. No AVIF, no animated PNG, no JPEG with arithmetic coding.

## Input

Mouse, touch, pen, wheel and keyboard with the usual events; text selection, clipboard, undo, drag and drop inside of
the page for `draggable="true"`, scrolling with momentum, input methods (Windows, Android, iOS).

Left out: pinch zoom, drag and drop from and to other programs, input methods on X11, and information for screen
readers. The lists of `<select>`, the calendar and the colour field are drawn inside of the view.

## Network

`http:`, `https:` (by the system), `data:`, `blob:` and `file:`; gzip, deflate and Brotli; redirects.

## Limits

- Calls of functions can be nested 12,000 deep, `JSON.stringify` and `structuredClone` handle 1,000 levels.
- Boxes nested deeper than 300 levels are not shown. CSS blocks may be nested 60 levels.
- The thread of a view needs a stack of at least 1 MB; 8 MB allow for the deepest pages and scripts.
- `localStorage` holds 10 MB.
