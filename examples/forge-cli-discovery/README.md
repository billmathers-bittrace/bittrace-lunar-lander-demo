# Call Forge from Rust

This small example isolates the discovery code used by Lunar Lander. It launches a separately installed Forge executable and checks the public JSON responses for `capabilities`, `agent-workflow`, and `agent-schema`. It does not train a model or contain the Forge API implementation, game source, model tables, or recordings.

1. Get and verify a [public CPU build of Forge](https://github.com/BitTrace-AI/forge-community/blob/main/docs/DOWNLOADS.md).
2. Install Rust 1.90 or later. From this example directory, run:

```powershell
cargo test --locked
cargo run --locked -- --forge-exe 'C:\path\to\forge.exe'
```

Pass the full path to a Forge executable you trust. The checks bound how long the caller waits and how much JSON it accepts. Before adapting the caller, read the schemas returned by the selected Forge release. Use the [public starter workflow](https://github.com/BitTrace-AI/forge-community/tree/main/examples/windows-cpu-starter) for a complete synthetic build, then the [Lunar Lander build guide](https://github.com/BitTrace-AI/forge-community/blob/main/examples/lunar-lander/BUILD_GUIDE.md) to see how an application prepares inputs and compares a learned pilot to a handwritten baseline.
