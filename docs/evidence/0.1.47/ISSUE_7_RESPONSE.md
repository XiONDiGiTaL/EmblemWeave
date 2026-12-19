# Ready-to-post response for issue #7

Copy everything below the line into https://github.com/XiONDiGiTaL/EmblemWeave/issues/7.

**About the screenshot:** the image line below points at `docs/evidence/0.1.47/native-linux-gameplay-arch.png`
in the canonical repository. If GitHub does not render it in the comment, drag that file into the comment
box while the text is open, let GitHub upload it, and replace the image URL with the one GitHub returns.
Do not post this file: post the text only.

---

Thanks for the report. Several parts of it are now answered, and I want to be exact about which ones.

**Native Linux support is available as of 0.1.47.** This is no longer a Windows-only project with a Linux
launcher: both the launcher and the game engine have native Linux builds. The engine is an x86-64 ELF
executable, it talks to Vulkan directly, and it needs no Wine, no Proton and no compatibility layer.

**The release includes a Linux x64 distribution next to the Windows one**, in the same release:
https://github.com/XiONDiGiTaL/EmblemWeave/releases/tag/v0.1.47

* `EmblemWeave-v0.1.47-linux-x64.tar.gz`: launcher **and** native engine, no build step, no Proton.
* `EmblemWeave-v0.1.47-windows-x64.zip`: the Windows build, unchanged.

Extract the archive, run `./EmblemWeave`, choose your own dump on **Game Setup**, press **Play**. The
Linux install steps are in
[docs/INSTALL.md](https://github.com/XiONDiGiTaL/EmblemWeave/blob/main/docs/INSTALL.md#install-the-native-linux-package).

**The Windows ZIP path-separator problem you hit was fixed in 0.1.36.** The archive entries use `/`, so
the tree comes out intact on Linux. Please do not read that fix alone as Linux support: it only made the
zip extract correctly.

**Native Linux gameplay was tested on one Arch Linux machine**, not in general. The run behind the
screenshot below:

| | |
| --- | --- |
| Distribution | Arch Linux (rolling) |
| Kernel | 7.3.8-arch1-1 |
| Desktop | KDE Plasma 6.8.4, Wayland session |
| GPU / driver | AMD Radeon RX 7900 XT, `amdgpu`, Mesa 26.3.1 (RADV NAVI31) |
| Version | EmblemWeave 0.1.47, from the published Linux archive |

The screenshot is the game running natively in that session: Chapter 1 "The White Bird" battle map with the
unit panel open. The evidence, including the engine log lines and the ELF check of the running process, is
in
[docs/evidence/0.1.47/NATIVE_LINUX_GAMEPLAY_EVIDENCE.md](https://github.com/XiONDiGiTaL/EmblemWeave/blob/main/docs/evidence/0.1.47/NATIVE_LINUX_GAMEPLAY_EVIDENCE.md).

![EmblemWeave 0.1.47 running natively on Arch Linux](https://raw.githubusercontent.com/XiONDiGiTaL/EmblemWeave/main/docs/evidence/0.1.47/native-linux-gameplay-arch.png)

**Steam Deck has not been independently validated.** No Deck hardware has been used for any part of this
work, so I cannot tell you it works in Game Mode. The documented route is still "build or take a release,
run it, and check the paths", with the Linux archive as the simpler starting point, in
[docs/STEAMDECK.md](https://github.com/XiONDiGiTaL/EmblemWeave/blob/main/docs/STEAMDECK.md). A report from
a Deck owner, with the log, would be the first real answer.

**Native Linux is still experimental, and one limitation matters for mods.** Windows code-mod DLLs cannot
be loaded by the native Linux runtime yet; RomFS-only mods and `.ips`/`.pchtxt` patches are not affected by
that limit. Most of the mods in the compatibility list are code mods, so please do not expect every mod to
work natively:
[docs/MOD_COMPATIBILITY.md](https://github.com/XiONDiGiTaL/EmblemWeave/blob/main/docs/MOD_COMPATIBILITY.md#native-linux).

Bug reports from Linux are welcome. The launcher's diagnostics export and `fefw.log` are the two things
that make a report actionable.
