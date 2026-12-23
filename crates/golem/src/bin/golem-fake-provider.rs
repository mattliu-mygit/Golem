//! `golem-fake-provider serve`: eevee-sandbox's fake provider, which tests name as a
//! provider's command in the config, with its state in `$FAKE_PROVIDER_STATE`. It serves the
//! contract with each environment as a folder on the Mac. `scripts/build-release` ships only
//! `golem`, never this.

fn main() -> std::process::ExitCode {
    eevee_sandbox::fake::serve_main("golem-fake-provider")
}
