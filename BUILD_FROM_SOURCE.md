# Build and modify Lunar Lander

The Windows x64 build below uses Rust (1.90 or later) and the MSVC C++ build tools. It does not need a Forge source checkout, a board, or a private model. For a first playthrough without compiling, use the [Windows release](https://github.com/billmathers-bittrace/bittrace-lunar-lander-demo/releases/tag/lunar-lander).

## Build and play

From this repository on Windows:

```powershell
cargo test --locked
cargo build --locked --bin bittrace-lunar-lander
.\target\debug\bittrace-lunar-lander.exe
```

Enter starts a round. Left/Right rotate, Up or Space fires the main engine, and Tab selects a pilot. Human and Rule modes work without any model files. Read [the original release notes](https://github.com/BitTrace-AI/forge-community/releases/tag/lunar-lander) for the controls and optional board setup.

## Compare both pilots on the same layouts

Verify the released Windows ZIP against its SHA-256 and extract it into a separate folder. The `models/current` directory in that ZIP is the frozen public evaluator bundle. Keep the entire bundle together, including its checksums. The demo source license does not replace the bundle's existing terms.

```powershell
$game = (Resolve-Path .\target\debug\bittrace-lunar-lander.exe).Path
$policy = 'C:\path\to\extracted-demo\models\current\policy.json'
$layout = @('--course', 'switchback-basin', '--family', 'validation', '--rounds', '4', '--seed', '20000')
& $game bench --mode rule @layout
& $game bench --mode forge --model $policy @layout
```

The unmodified source build produced 2/4 Rule landings and 4/4 Forge landings in this quick replay. A larger replay on the four held-out courses (128 layouts each, seeds 0–127) reproduced 443/512 and 511/512, respectively. These are arcade simulation results, not a hardware test of this source build.

## Make a change and build a new pilot

- [`src/game.rs`](src/game.rs) contains the game physics and landing criteria; [`src/rule.rs`](src/rule.rs) is the handwritten pilot. Change a rule first and rerun the exact same layout list. If you change physics or feature semantics, do not assume the frozen pilot remains valid.
- [`src/features.rs`](src/features.rs) converts game observations into model inputs. [`src/forge_play.rs`](src/forge_play.rs) combines the three decisions into game controls. The [standalone Rust caller](examples/forge-cli-discovery/) is a small example of discovering the public CLI and schemas.
- To produce a new pilot, use the [public, worked Forge training exercise](https://github.com/BitTrace-AI/forge-community/blob/main/examples/lunar-lander/BUILD_GUIDE.md). Point it to your rebuilt game and the separate public Forge executable. Keep training and selection layouts separate from the final held-out layouts. Compare full flights, not just whether individual key presses match.
- The [AVR application adapter](firmware/) drives the arcade protocol and calls generated graph functions. It does not contain the generated graphs or the Forge engine. The tested desktop replay above does not validate a newly built AVR image.
