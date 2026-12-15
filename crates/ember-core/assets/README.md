# Bundled model

`stampnet.bin` is the trained stamp reader, made by `tools/stampnet/train.py` and committed by
the **Train stamp reader** workflow. `stampnet_check.bin` is one input with the output the Rust
code must reproduce (checked by `stampnet::tests::bundled_model_matches_python`), and
`stampnet.txt` says how it was trained and how well it read held-out *synthetic* stamps.

If these files are missing the engine still builds and falls back to the seven-segment reader.
