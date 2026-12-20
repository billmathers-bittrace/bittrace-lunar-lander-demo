# BitTrace Lunar Lander

Fly a green-vector arcade lander, watch the handwritten and Forge pilots on Windows, or run the Forge pilot on a supported 8-bit board.

- [Download the Windows x64 demo and see its SHA-256](https://github.com/billmathers-bittrace/bittrace-lunar-lander-demo/releases/tag/lunar-lander). Extract the entire ZIP and open `BitTrace Lunar Lander.exe`. No Forge installation or board is needed for the PC modes.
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
