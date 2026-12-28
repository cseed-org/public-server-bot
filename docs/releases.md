# Releases

1. Set the version in `Cargo.toml` and `Cargo.lock` in a pull request. If there is a new migration, say that nobody can go back past it.
2. Once CI, Security and CodeQL have passed on `main`, tag that commit: `git tag v1.2.3 <commit>`, then `git push origin v1.2.3`.
3. The [Release workflow](https://github.com/cseed-org/public-server-bot/actions/workflows/release.yml) tests and publishes the image for x64 and ARM64, with proof of where it was built. Its page shows the line for `.env`.

Releasing deploys nothing: [update](deploy/updating.md) the bot.
