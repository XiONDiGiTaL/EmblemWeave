# Mod preview cards

Hovering a mod's title (or focusing it with the keyboard) shows a preview card
after a short delay. The card is informational: clicking the mod, its toggle,
its links and its buttons still work as before.

Installed mods and the GameBanana listing share one panel. The same code draws
both, and both are keyed by the GameBanana mod id, so a page read once serves
the listing row and the installed row of that mod.

## Where the information comes from

A GameBanana listing row carries the title, model kind, author, version, like
count and page URL, and nothing else: the feed has no summary and no images.
An installed mod that came from GameBanana records its mod id, page URL and
name in `emblemweave.json`. Either row is enough to open the panel: it shows
those fields straight away, and builds the page link from the mod id when the
record has no URL.

The summary and the preview image come from GameBanana API v11, which is asked
for the page's `_sName`, `_sText`, `_sVersion`, `_sProfileUrl`, `_aSubmitter`
and `_aPreviewMedia` in one request once the card has actually opened. HTML in
`_sText` is reduced to plain text. Thumbnails prefer the 530 px preview and are
fetched only from GameBanana image hosts.

Reads are lazy and bounded. A row starts no request while the pointer merely
passes over it: the card opens on what the row already knows and asks for the
page only after the hover delay, so a sweep down a long list cannot leave a
download behind for every row it crossed. At most two page reads run at once;
a row that found both slots busy is not marked as attempted and asks again on
a later frame.

The response is cached in `<config dir>/mod-info-cache.json`. A stale entry is
shown immediately and refreshed once per launcher session; a failed refresh
keeps the previous cached values, and a card never waits on the network before
showing the name and page link it already has. The cache is launcher-owned; the
game runtime and NXP plugins do not use this network path.

Bundled and manual mods do not have a GameBanana page. They show a neutral
source line and only the metadata the launcher actually has. Trinity Core is a
bundled first-party component and gets a dedicated card: the official
`apps/emblemweave/assets/trinity.png`, the name Trinity Core, author XiØN, the description
"A unified code-mod plugin for EmblemWeave, fefw-recomp, and ObeliskChamber."
and links to https://github.com/XiONDiGiTaL/Trinity and https://github.com/XiONDiGiTaL. It is not presented as a
GameBanana download.

## Offline fallback

With no network and no cache, a card still opens: the row's own title, author,
version and page link are drawn, and the preview image is simply absent. When a
stale cache entry exists it is preferred to the row's fields, because it was
written by GameBanana rather than by the install. A page that fails to load
leaves the launched card in place instead of closing it.

## Interaction

- The card appears after roughly 320 ms of hover and stays while the pointer
  moves into it.
- A short grace period avoids flicker when moving between neighboring rows.
- It is clamped to the launcher window, so it does not open off-screen.
- Descriptions are truncated to 420 characters; a cut ends with an ellipsis
  rather than in the middle of a word, so long text never grows without bound.
- Rows remain selectable, links stay clickable and the card does not take focus.

The keyboard path uses the same row hover/focus state. The launcher has no
controller cursor for this surface; the card is additive information, not a
required step for mod management or installing.

## Tests and limits

`mods::tests::gamebanana_page_details_become_a_readable_card` covers the API
field mapping, HTML reduction, author link and 530 px image choice.
`a_listing_row_seeds_the_panel_before_its_page_is_read` covers what a feed row
brings on its own, including the page link built from the mod id, and
`an_installed_mod_seeds_the_panel_from_its_install` covers the install's own
record. The cache is best-effort; a deleted page or an offline network leaves
the last known values in place. A stale cache entry was shown for a page id
GameBanana does not serve, so the fallback is exercised by the same run.

The layout has been checked in `--screenshot` runs at 1440x900 and 1120x720: a
420-character description, a long title crossing the window's right edge (the
card moves under the title when neither side has room), the Trinity card near
the bottom of a 720-high window (kept fully on screen by its measured height),
and the pointer moving from the title into the card. The timings are unit
tested (`the_card_waits_before_showing_and_leaves_after_its_grace`), as is the
keyboard path (`the_card_lets_go_when_keyboard_focus_leaves_the_title`).

The GameBanana listing itself has not been laid out with a card open since the
two lists were joined; a card over a listing row uses the same panel and the
same anchor rules as an installed row, but that surface still needs a
screenshot pass.
