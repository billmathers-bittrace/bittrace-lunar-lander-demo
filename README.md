# BitTrace Lunar Lander

Fly a green-vector arcade lander, watch the handwritten and Forge pilots on Windows, or run the Forge pilot on a supported 8-bit board.

- **[Download the complete Windows x64 game ZIP (includes Forge PC)](https://github.com/billmathers-bittrace/bittrace-lunar-lander-demo/releases/download/lunar-lander/BitTrace-Lunar-Lander-Windows-x64.zip)** · [Release and SHA-256](https://github.com/billmathers-bittrace/bittrace-lunar-lander-demo/releases/tag/lunar-lander).
  Extract the entire ZIP to a folder (do not run only the EXE from inside the archive). Open `BitTrace Lunar Lander.exe` from the extracted folder. The built-in PC pilot does not require `models/current/`. From the opening screen press **Tab twice** for Forge (PC), then **Enter**. No Forge installation or board is needed.
  GitHub's separate **Source code (zip)** and **Source code (tar.gz)** downloads do not contain the frozen Forge evaluator files; use the complete game ZIP above for the ready-to-play pilot.

**Embedded Forge PC:** The current December 26 release links the three frozen model exports into the game executable. Default PC play does not load external evaluator DLLs. All 576 native reference rows and 512 paired validation layouts matched the previous build. The original DLL bundle remains included for optional board and developer workflows. The executable is unsigned, so restricted Windows configurations may still require trusted publisher signing. See the Windows troubleshooting section below.
- [Build guide](https://github.com/BitTrace-AI/forge-community/blob/main/examples/lunar-lander/BUILD_GUIDE.md) · [Model card](https://github.com/BitTrace-AI/forge-community/blob/main/examples/lunar-lander/MODEL_CARD.md) · [Technical discussion](https://github.com/BitTrace-AI/forge-community/discussions/18)

**For agents and developers:** [Build the Rust Forge CLI caller](examples/forge-cli-discovery/) to check capabilities and discover public schemas. This is a compact entry point to the public Forge interface.

[Build and modify the game from source](BUILD_FROM_SOURCE.md). The Rust game, handwritten pilot, Forge caller and AVR application adapter are included. The frozen Forge evaluators are obtained separately from the verified public game download.

## Windows 11: Smart App Control blocks the game

If Windows reports an unverified publisher, "Bad Image" with status `0xc0e90002`, or Application Control error 4551, Windows security policy may be blocking the unsigned program or an evaluator DLL in an older package. This was observed on a Windows 11 test PC even with the current embedded-PC executable.

- Download the current ZIP from the official release and verify its published SHA-256 before extracting. A matching hash is an integrity check, not a trusted publisher signature.
- Smart App Control has no individual app exception. The recommended approach is to leave protection enabled and contact BitTrace about the block. Microsoft provides a [free file-review portal](https://www.microsoft.com/en-us/wdsi/filesubmission); a review does not guarantee an approval.
- On a personally owned, unmanaged PC, the owner can review the setting under **Windows Security → App & browser control → Smart App Control settings**. Turning it off affects protection for **all applications**, not just this demo. Consult [Microsoft’s Smart App Control FAQ](https://support.microsoft.com/en-us/windows/security/threat-malware-protection/smart-app-control-frequently-asked-questions) for the official setting and re-enabling limitations. Do not change organizational policy on a managed PC; contact its administrator instead.

Forge PC works without a separate Forge installation. If Smart App Control blocks the unsigned release, the game cannot start until Windows trusts it or the owner independently changes that policy. A trusted signed release is the preferred long-term solution.

## Run it, change it, reuse the method

1. **Run it.** Verify the [Windows ZIP and checksum](https://github.com/billmathers-bittrace/bittrace-lunar-lander-demo/releases/tag/lunar-lander). Fly manually, then watch the handwritten and Forge pilots on the same course.
2. **Change one thing.** Follow [Build from source](BUILD_FROM_SOURCE.md). Start with the handwritten pilot in [`src/rule.rs`](src/rule.rs), keep the four validation seeds fixed, and compare full landings and scores. The game source can use the verified frozen pilot from the released ZIP.
3. **Try Forge on your own task.** Use the [worked training guide](https://github.com/BitTrace-AI/forge-community/blob/main/examples/lunar-lander/BUILD_GUIDE.md) to collect inputs, fit and export a candidate, then compare full flights against a handwritten baseline. The [Rust caller](examples/forge-cli-discovery/) shows how to discover the public CLI and schemas.

## Licensing

The BitTrace-authored **demo application source** in this repository is available under the [MIT License](LICENSE), including commercial reuse of that source. Third-party dependencies retain their own licenses.

MIT does not cover the Forge engine or API implementation, Forge binaries, separately distributed models or generated artifacts, or other proprietary BitTrace IP. A commercial product that uses or incorporates Forge or other proprietary BitTrace IP requires the applicable BitTrace commercial license under the [Forge terms and licensing](https://bittrace.ai/licensing/). That requirement does not apply merely because you used or modified the MIT-licensed demo application source. The downloadable packages retain their existing terms.

This repository is the public release and source home for the demo. For Forge itself, use [Forge Community](https://github.com/BitTrace-AI/forge-community). The [original release](https://github.com/BitTrace-AI/forge-community/releases/tag/lunar-lander) remains available for existing links.
