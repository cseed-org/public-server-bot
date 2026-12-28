# Releases

1. Set the version in `Cargo.toml` and `Cargo.lock` in a pull request.
2. Once it is on `main` and CI, Security and CodeQL have passed there, tag that commit: `git tag v1.2.3 <commit>`, then `git push origin v1.2.3`.
3. The [Release workflow](https://github.com/cseed-org/public-server-bot/actions/workflows/release.yml) builds and tests the image for x64 and ARM64, publishes it with proof of where it was built, and shows the line for `.env` on the run's page. It refuses a commit that is not on `main` or has not passed, a tag that is not the version in `Cargo.toml`, and a version that exists.

If the version has a new migration, say so in the pull request: nobody can go back past it.

Releasing deploys nothing. [Update](deploy/updating.md) says how to install a version.
