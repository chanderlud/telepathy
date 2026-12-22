# Rust API design

Expose behavior and keep state private. A public field bypasses invariants and turns later validation, lazy initialization or a new representation into a breaking change, including for the generated Flutter bindings.

- Avoid new `pub` fields. Use `pub(crate)` for state that only construction needs.
- Prefer constructors, builders, methods, traits, enums and focused accessors.
- Public fields are acceptable for deliberately transparent, trivial DTOs, FFI types and newtypes. Document why.
- Test harnesses and fixtures follow the same rules.
