# Make your own theme

A BananaSplit theme is **one CSS file** in this folder. Drop it in, and it shows
up in MENU ▸ Theme next to Classic, Console and Milky Way, with your name on it.
You don't need to touch any Rust, HTML or JavaScript.

## The file

`gui/themes/<id>.css`. The `<id>` is 1-32 of `a-z`, `0-9` and `-`. It is what
the config file and the API use (`look = <id>`). It starts with this header:

```css
/* name: My Theme
   author: your-github-name
   base: console
*/
:root[data-look] {
  --bg: #000;
  --text: #c9eac2;
  --green: #54ff3d;
  /* ... */
}
.strip { border-radius: 0; }
```

- `name`: the text on its button, 1-24 letters, digits, spaces and `. - _ ! +`.
- `author`: your GitHub user name. The button's tooltip and the README credit it.
- `base`: the built-in look yours is drawn over, `classic` or `console`. Your CSS
  comes after it, so you only write what you change.

Your file is only switched on while it is the chosen theme, so plain selectors
are fine. Set colours on `:root[data-look]`: that beats the base's own
`:root[data-theme="light"]`. Your theme then looks the same in Dark and Light.
To have a light version, add `:root[data-look][data-theme="light"] { ... }`.

The colour variables (`--bg`, `--panel`, `--text`, `--green`, `--red`, ...) are
in the `:root` blocks at the top of `gui/gui.html`, under
`<style data-look="classic">` and `<style data-look="console">`. The page's class
names (`.strip`, `.knob`, `.fader`, `.top`, `.recorder`, ...) are in the same file.

There is one empty element for you: `<div class="look-title" hidden>` at the top
left, before the BananaSplit name. Give it `display: block` and a picture as
its background to show a title or logo. `stinkyway.css` does that.

## The rules (checked on every build)

A theme can come from anyone, so it may only change how the page looks. The
build, and a CI job on every pull request, stop on a file that:

- loads anything: no `@import` and no web addresses. `url()` only takes an image
  written into the file, as `data:image/svg+xml,...` (with `<` written as `%3C`)
  or base64 `png`, `gif`, `webp` or `jpeg`. An SVG may not hold scripts, links,
  `<image>`, `<use>`, `<style>` or `on...=` attributes;
- has `<` or `\` anywhere (no CSS escapes), or control characters;
- uses at-rules other than `@media`, `@supports` and `@keyframes` (so no
  `@font-face`: use fonts people already have, with a fallback);
- uses `image-set`, `expression`, `javascript`, `behavior` or `binding`;
- is bigger than 64 KB, or takes the name of a built-in look.

On top of that, a maintainer reads every theme before it is merged. Please
also keep these, since the check cannot see them:

- every control stays visible and readable (enough contrast, nothing hidden
  that the mixer needs);
- `content:` adds decoration, not text that could be taken for the app's own
  (no fake messages or buttons);
- motion respects `@media (prefers-reduced-motion: reduce)`, and nothing moves
  forever: the mixer runs all day, and repaints cost CPU.

## Try it

Build and run the app (see [CONTRIBUTING.md](../../CONTRIBUTING.md)) and pick
your theme in MENU ▸ Theme. Without a running mixer, take pictures of it with
the page test kit: `LOOK=<id> python3 gui/tests/pages/readme_shots.py OUTDIR`
(headless Firefox and `geckodriver`, see `gui/tests/pages/README.md`).

Then check the file by itself:

```sh
rustc --edition 2024 --test gui/theme_check.rs -o /tmp/theme-check && /tmp/theme-check
```

The Soundboard (a separate egui window) cannot read CSS: it shows a theme in
its own colours only when `soundboard/src/look.rs` has a row for it, and
Classic otherwise. Adding that row is optional; we can do it when we merge.

## Share it

Open a pull request that adds only your `.css` file, with a screenshot in Dark
(and Light, if it has one). Or open a "Share a theme" issue with the file
attached. Your theme goes into the next release, and the README lists it with
your name.
