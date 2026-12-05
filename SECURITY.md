# Security policy

## Supported versions

Justice is pre-alpha. Security fixes are applied to the `main` branch; there are no maintained release branches yet.

## Reporting a vulnerability

Please **do not open a public issue**. Use GitHub's private vulnerability reporting:

1. Go to the repository's **Security** tab.
2. Choose **Report a vulnerability**.
3. Include a description, reproduction steps, affected versions and any suggested fix.

You will receive an acknowledgement as soon as possible. Please allow time for a fix before public disclosure.

## Scope

Relevant issues include:

- Memory-safety bugs in the engine or project parser
- Path traversal or arbitrary file write through project files
- Denial of service through malformed projects (infinite loops, unbounded allocation)
- Unsafe plugin loading or sandbox escapes (when plugin hosting lands)
- Supply-chain issues in dependencies

Out of scope:

- Bugs that require a malicious local user with the same privileges
- Issues in third-party plugins
- Social engineering

## Practices

- The project parser validates all input and rejects paths outside the project directory.
- The workspace forbids `unsafe` code.
- Dependencies are reviewed and kept current.
- Release artifacts will be signed and checksummed.
