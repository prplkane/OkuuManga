# OkuuManga desktop styles

**Manga print** is OkuuManga’s palette. Near-black type and outlines sit on off-white stock, with screentone grays for dividers and secondary text. Vermilion is the spot ink for actions, keyboard focus and items that need attention. The header carries a single 16 × 16 pixel book stamp, and queue states use square indicators. A faint manga-ink sakura branch, drawn in black, white and gray, sits at the header’s right edge and fades toward the title. It stays still and is hidden in windows narrower than 48rem. [Open the offline style reference](style-preview.html) · [Book stamp](../apps/desktop/src/styles/pixel-book.png) · [Sakura branch](../apps/desktop/src/styles/sakura-tree.svg)

| Theme | Colours |
| --- | --- |
| Light | Paper `#F4F3EF`, ink `#191919`, tone `#71716D`, vermilion `#BA3425` |
| Dark | Charcoal `#171717`, paper-white type `#F5F4EF`, tone `#91918B`, vermilion `#FF7964` |

The interface uses the bundled IBM Plex fonts. The preview shows a manga panel and transfer queue in both themes so you can judge the interface against the artwork.

The Windows Desktop and title-bar icons use the same pixel book on the Manga print header tile. The executable embeds ten sizes from 16px through 256px with sharp pixel edges. [Windows icon](../apps/desktop/src-tauri/icons/icon.ico) · [32px tile](../apps/desktop/src-tauri/icons/32x32.png)

## Use in the desktop app

When creating the React entry in `apps/desktop/src`, import `./styles/index.css` once. The stylesheet loads the shared tokens, the Manga print palette and local fonts. The reference page uses this same entry and opens directly from disk. [Stylesheet](../apps/desktop/src/styles/index.css) · [Font license](../apps/desktop/src/styles/fonts/OFL.txt)

The app follows the system appearance until `data-theme` on `<html>` is set to `paper` or `night`. Remove `data-theme` to follow the system again. Feature CSS consumes semantic variables such as `--color-action` and `--color-focus`. [Base tokens](../apps/desktop/src/styles/tokens.css) · [Manga print](../apps/desktop/src/styles/preset-manga.css)

## Selected tabs and keyboard focus

A 3px underline marks the selected workspace in the palette’s action colour. A 2px rectangular outline, offset by 2px, shows keyboard focus around the whole tab. Both marks appear when the selected tab has keyboard focus. Press **Tab** to move into the panel. The underline stays on the tab and the focus outline moves into the panel. Both marks use vermilion.

Reserve a transparent bottom border on every inactive tab so the labels stay aligned. Use `aria-selected="true"` for the underline and `:focus-visible` for the outer box. Keep room around the strip for all four edges of the outline. The desktop and its style reference share these rules. [Try the keyboard example](style-preview.html#tab-examples) · [Shared stylesheet](../apps/desktop/src/styles/index.css) · [Shape tokens](../apps/desktop/src/styles/tokens.css)

## Apply it to the reading workflow

| Surface | Convention |
| --- | --- |
| Library and packing preview | Use Plex Sans for titles and controls. Give long series names and translated titles room to wrap. Present cover art in its own colors and page previews in the selected conversion profile. |
| Download and sync queues | Align page counts, sizes and volume numbers with `.readout`. Pair each square indicator with a status label. In Manga print, “Imported” uses ink, “Waiting for Kobo” uses gray and “Needs space” uses vermilion. |
| My Reader | Lead with the installed book catalog, search and reading status. Show current and proposed titles together before a metadata edit. Identify where changes are saved. Use the palette’s action color for the primary action and a verb such as “Remove” on a destructive control. |
| Controls and panels | Use the shared 4 px spacing scale, 2–6 px corners, single-pixel borders and a visible keyboard focus ring. Separate rows with hairlines. Reserve a hard offset shadow for a panel that needs emphasis. |

Check the affected view at a narrow and a desktop width, in light and dark. Tab through the controls and verify that the reader can identify focus, selection and transfer status.
