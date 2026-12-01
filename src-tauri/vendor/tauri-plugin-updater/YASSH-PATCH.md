# YetAnotherSSHClient updater patch

Based on tauri-plugin-updater 2.14.0 (crates.io).

RPM updates use dnf5/dnf or zypper when available to resolve package dependencies,
with rpm -U --replacepkgs as a fallback. Commands use fixed system paths and
receive the package path as a separate argument. The updater still verifies the
release signature before installation; package manager signature policy is unchanged.

Capture transaction output for actionable errors. A failed pkexec transaction or
cancelled authentication ends the attempt without repeated password prompts.
When pkexec is unavailable, retain the graphical sudo fallback and drain both
output pipes with wait_with_output. No password is logged or included in errors.

Other installer formats are unchanged.
