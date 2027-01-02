# GameBanana main-menu entry

The runtime supports an opt-in main-menu entry, off by default. The runtime has
the fixed browser action and generates the text override from the player's own
dump; the launcher exposes the opt-in as a host feature. No game text or
pre-patched message file is shipped.

## What the menu actually is

The main-menu DLC entry is game text, not an executable string. It comes from
the compressed message table:

```text
romfs/Msg/<language>/System.msbt.zst
```

The English (USen) message table contains the following labels and values. The launcher reads the player's own dump; no pre-patched message file is shipped.

| Label | USen value |
| --- | --- |
| `MID_Title_eShop` | `DLC` |
| `MID_Title_eShop_Help` | `This will take you to Nintendo eShop, where you can view DLC (downloadable content).` |
| `MID_Title_eShop_Help_Confirm` | `Do you want to open Nintendo eShop?` |
| `MID_Title_eShop_Restart_Message` | `Once your download is complete, close and then restart Fire Emblem: Fortune's Weave to access the purchased DLC.` |

The same labels exist in `EUen`, all the European languages, `JPja`, `KRko`,
`CNzh` and `TWzh`. The localized values are in those files; the generated
override updates every `Msg/<language>` file it can read.

The entry's position, styling and navigation are not separate resources: the
message is referenced by the existing menu layout. Replacing the text does not
move the entry, change its icon or change the confirmation dialog's layout.

The dialog is game UI too. Pressing Yes eventually calls the eShop library
applet; pressing No never calls it. Replacing
`MID_Title_eShop_Help_Confirm` changes the question and keeps the dialog's
buttons and behavior.

### The text table's encoding

Despite the `FF FE` bytes at 0x08, the TXT2 strings are **UTF-8 byte strings**:
`DLC` is stored as `44 4c 43 00`, and the next label starts at its own offset.
Writing UTF-16LE into that table makes the game draw only `M` from `Mods` and
leaves the rest of the string as garbage. The runtime therefore treats each
string as opaque bytes and refuses a table whose first string looks like
UTF-16LE (`44 00 4c 00`), instead of writing the wrong encoding.

## Implementation

### Runtime opt-in

`[WeaveCore] gamebanana_menu = 0` in `emblemweave.ini`, default off. The launcher writes it
from **Graphics → GameBanana menu** with the text saying it is a host feature,
not a mod. There is no URL field: the target is the constant
`https://gamebanana.com/games/26274`.

### Fixed browser action

`runtime/src/services/gamebanana.cpp`:

- `open_for_shop()` checks the setting and that the text override exists, then
  calls `opener(kUrl)`.
- `open_for_shop_async()` runs that on a detached host thread. The applet
  service must not hold its lock or the guest's `Start` call while Windows
  starts a cold browser; the synchronous version froze the game for the rest of
  the run when tested.
- Windows uses `ShellExecuteW(nullptr, L"open", url, nullptr, nullptr,
  SW_SHOWNORMAL)` and checks the result against 32. No command line is built,
  no `system()` or shell is used, and the URL is not configurable.
- POSIX uses `fork`/`execlp("xdg-open", ...)`, also without a shell.
- The applet's result stays `kAppletCanceled` (0x2C80), so the game's
  `ShowShopPage` path remains on its known-safe branch.

`runtime/src/services/am.cpp` calls the async action when the shop applet
starts; the applet still logs and finishes canceled immediately.

### Locally generated text override

`runtime/src/services/gamebanana.cpp` parses the MSBT section table, walks
LBL1, and rebuilds only TXT2. Every preceding section (`LBL1`, `ATO1`, `ATR1`,
`TSY1`) and every tag is copied byte for byte; only the header's file size and
TXT2 change. TXT2 offsets are rebuilt for the new string lengths and the result
is read back before it can reach the game. The four `MID_Title_eShop*` labels
become:

- `Mods`
- `Browse community mods for Fire Emblem: Fortune's Weave on GameBanana.`
- `Do you want to open GameBanana?`
- `The GameBanana page has been opened in your browser. Press Next to return to the title menu.`

The source is the player's extracted `[fs] romfs` folder and the folders in
`[fs] romfs_overlay`, first match per language. Each language's
`Msg/<language>/System.msbt.zst` is decompressed, patched, recompressed with
zstd and written to a temporary folder, which `fs.cpp` installs as a RomFS
overlay **below** installed mods. Nothing is written into the game dump. If no
message file can be read or patched, the menu text is left alone and the
browser is not opened: the two halves never ship separately.

## Verification

Built with `game-build/scripts/build_weavecore.ps1` and tested on the installed
data (`<install-folder>`), using a copy of the installed save so the player's save
was not changed.

| Check | Result |
| --- | --- |
| Unit tests: `ctest -R '^svc_gamebanana$'` | 4 tests passed (`gamebanana_patches_the_menu_labels_and_leaves_the_rest`, malformed/foreign rejection, zstd, generation and browser gating). |
| Local generation on installed data | 12 language files generated from the player's own Msg files and the log reported 12 generated menu language(s); no source file changed. |
| Title menu with the setting on | The fourth entry reads **Mods**; hovering it shows the GameBanana help text. |
| Confirm dialog | Reads **Do you want to open GameBanana?** with No selected by default. |
| No | The dialog closed, the title menu returned, and `weavecore.log` has no browser action. |
| Yes | `am: library applet 0x1000014 started ... canceled`, then `gamebanana: opened https://gamebanana.com/games/26274 in the default browser; the shop applet still ends canceled`; the restart notice shows the new text; Next returns to the title menu; no crash or stuck applet. |
| Setting off | No `gamebanana` log line and no generated overlay: the normal DLC path is untouched. |

A separate clean-save run that skipped the opening movie with PLUS hit an
unrelated `audren` heap-corruption crash (`0xC0000374`); it is not on this
feature's path and was not used for the verification above.

### Not verified / limits

- Only the English (USen) menu was inspected visually. The generated override
  exists for all 12 installed languages and uses the same English labels, but
  each language's on-screen layout was not checked one by one.
- The launcher toggle was added to the source; a rebuilt launcher was not
  exercised for this report. The ini key was tested directly.
- The 30 fps path was not re-run; the feature does not depend on frame rate.

## Evidence

- Implementation: `runtime/src/services/gamebanana.cpp`,
  `runtime/include/nxrt/gamebanana.h`, `runtime/src/services/am.cpp`,
  `runtime/src/services/fs.cpp`, `runtime/src/platform/{win32,posix}`,
  `runtime/tests/test_svc_gamebanana.cpp`, `runtime/docs/CONFIG.md`.
- Browser action in the applet path: `runtime/src/services/am.cpp`
  (`open_for_shop_async`) and `runtime/src/services/gamebanana.cpp` (`kUrl`,
  `open_for_shop`, `ShellExecuteW`).
- Text generation and MSBT handling: `runtime/src/services/gamebanana.cpp`
  (`patch_msbt`, `patch_msbt_zst`, `ensure_text_override`).
- Shop applet path: `runtime/src/services/am.cpp`, `kAppletIdShop`,
  `cancelled_applet` and the `GetResult` handler.
- Installed game: update 131072; runtime host
  `data\play\weavecore.exe` in the installation folder; installed data and save were reused
  by the test run through a temporary ini.
