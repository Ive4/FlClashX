enum CoreEngine {
  go('Go (mihomo)', 'FlClashCore'),
  rust('Rust (meow-rs)', 'FlClashCoreRust');

  const CoreEngine(this.label, this.executableStem);

  final String label;
  final String executableStem;
}
