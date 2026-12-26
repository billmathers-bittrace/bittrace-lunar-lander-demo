# BitTrace Lunar Lander

Fly a green-vector arcade lander, watch the handwritten and Forge pilots on Windows, or run the Forge pilot on a supported 8-bit board.

- **[Download the complete Windows x64 game ZIP (includes Forge PC)](https://github.com/billmathers-bittrace/bittrace-lunar-lander-demo/releases/download/lunar-lander/BitTrace-Lunar-Lander-Windows-x64.zip)** · [Release and SHA-256](https://github.com/billmathers-bittrace/bittrace-lunar-lander-demo/releases/tag/lunar-lander).
  Extract the entire ZIP to a folder (do not run only the EXE from inside the archive). Open `BitTrace Lunar Lander.exe` with `models/current/` beside it. From the opening screen press **Tab twice** for Forge (PC), then **Enter**. No Forge installation or board is needed.
  GitHub's separate **Source code (zip)** and **Source code (tar.gz)** downloads do not contain the frozen Forge evaluator files; use the complete game ZIP above for the ready-to-play pilot.

**Windows application control:** This release's EXE and evaluator DLLs are unsigned. Windows may block an evaluator with a “Bad Image” error (status `0xc0e90002`) under an enforced application-control policy. The December 26 rebuild passed local Forge PC tests but still encountered OS error 4551 (Application Control blocked the evaluator DLL) on an affected Windows laptop. If this happens, keep Windows security enabled; redownloading alone does not resolve the policy restriction. A trusted signed release is needed for affected configurations.
- [Build guide](https://github.com/BitTrace-AI/forge-community/blob/main/examples/lunar-lander/BUILD_GUIDE.md) · [Model card](https://github.com/BitTrace-AI/forge-community/blob/main/examples/lunar-lander/MODEL_CARD.md) · [Technical discussion](https://github.com/BitTrace-AI/forge-community/discussions/18)

**For agents and developers:** [Build the Rust Forge CLI caller](examples/forge-cli-discovery/) to check capabilities and discover public schemas. This is a compact entry point to the public Forge interface.

[Build and modify the game from source](BUILD_FROM_SOURCE.md). The Rust game, handwritten pilot, Forge caller and AVR application adapter are included. The frozen Forge evaluators are obtained separately from the verified public game download.

## Run it, change it, reuse the method

1. **Run it.** Verify the [Windows ZIP and checksum](https://github.com/billmathers-bittrace/bittrace-lunar-lander-demo/releases/tag/lunar-lander). Fly manually, then watch the handwritten and Forge pilots on the same course.
2. **Change one thing.** Follow [Build from source](BUILD_FROM_SOURCE.md). Start with the handwritten pilot in [`src/rule.rs`](src/rule.rs), keep the four validation seeds fixed, and compare full landings and scores. The game source can use the verified frozen pilot from the released ZIP.
3. **Try Forge on your own task.** Use the [worked training guide](https://github.com/BitTrace-AI/forge-community/blob/main/examples/lunar-lander/BUILD_GUIDE.md) to collect inputs, fit and export a candidate, then compare full flights against a handwritten baseline. The [Rust caller](examples/forge-cli-discovery/) shows how to discover the public CLI and schemas.

## Licensing

The BitTrace-authored **demo application source** in this repository is available under the [MIT License](LICENSE), including commercial reuse of that source. Third-party dependencies retain their own licenses.

MIT does not cover the Forge engine or API implementation, Forge binaries, separately distributed models or generated artifacts, or other proprietary BitTrace IP. A commercial product that uses or incorporates Forge or other proprietary BitTrace IP requires the applicable BitTrace commercial license under the [Forge terms and licensing](https://bittrace.ai/licensing/). That requirement does not apply merely because you used or modified the MIT-licensed demo application source. The downloadable packages retain their existing terms.

This repository is the public release and source home for the demo. For Forge itself, use [Forge Community](https://github.com/BitTrace-AI/forge-community). The [original release](https://github.com/BitTrace-AI/forge-community/releases/tag/lunar-lander) remains available for existing links.
