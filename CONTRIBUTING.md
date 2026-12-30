# Contributing to FileWiz

## Report a problem or suggest an idea

Check the [open issues](https://github.com/BatchRouter/FileWiz/issues) and use the **Bug report** or **Feature request** form. Include your version or URL, the relevant platform, and the behavior you expected. Follow [SECURITY.md](SECURITY.md) to report security issues privately.

## Make a change

1. Fork the repository and create a topic branch from `dev`.
2. Run the relevant checks below. Keep the changes focused and explain how you tested them.
3. Open a pull request against `dev` and link the related issue. A maintainer will review it.

Maintainers promote verified changes from `dev` to `main` by pull request.

## Check your changes

On a Windows x64 test machine with Rust and the Windows SDK installed, run the same locked checks as CI.

```powershell
cargo fmt --all -- --check
cargo clippy --locked --release --all-targets -- -D warnings
cargo test --release --locked
cargo build --release --locked --bins
```

Test changes to file operations using files in a temporary directory. Include the action, selection, and expected result in the pull request. Read [AGENTS.md](AGENTS.md) for shared Wiz development guidance.

Contributions are covered by the [project license](LICENSE). Please follow our [code of conduct](CODE_OF_CONDUCT.md).

## Publish the download page

The website keeps the previous download links until all assets are published. After the tag workflow finishes, run the Product website workflow on `main` to publish the new links. The Pages check uses `HOLD` to defer publication if the release is missing, a draft or a prerelease, or lacks any linked package. A missing link in the page itself still fails the check.
