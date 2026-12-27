# Contributing

Bug reports are welcome, above all from Linux and macOS: nobody has tried those versions on a real computer yet. A report that says "it works on my machine" helps there too.

For a bug, open an issue with your system, the output of `antidorm version` and `antidorm status`, what you ran and what you expected.

## Work on the code

You need a stable Rust toolchain. Before you open a pull request, run what the automated checks run:

```sh
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test --locked
```

- For a new command or option, open an issue first, so nobody writes code that does not fit.
- Keep a pull request to one change. A fix comes with a test that fails without it, where a test is possible.
- If you change what a command does, update `README.md`. If you know Turkish, update `README.tr.md` too; if not, say so in the pull request.
- If you tried the change on a real computer, say which system. The automated checks cannot see whether a computer really stays awake.

## License

By contributing you agree that your work is published under the [GPL-3.0](LICENSE).
