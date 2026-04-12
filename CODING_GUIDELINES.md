# Coding Guidelines

These guidelines apply across the repository, not just to one file or module.

## General Construction Rules

- Do not add trivial constructor helpers when a struct literal or existing constructor already expresses the same thing clearly.
- Prefer direct struct literals for plain data construction unless a dedicated constructor enforces invariants, hides non-obvious setup, or materially improves readability.

## Documentation Maintenance

- After every code edit, check whether the relevant documentation should also be updated.
- When behavior, public APIs, invariants, workflows, or module responsibilities change, update the corresponding docs in the same task.
