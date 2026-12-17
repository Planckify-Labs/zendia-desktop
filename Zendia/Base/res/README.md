# Resources

Files Zendia installs and loads at run time:

- `keyboard/`: the shipped keyboard profiles, `standard.toml` (the default) and `vim.toml`. They use the same format as
  the profiles users write.
- `automation-world/`: the scripts that run in each page's Automation World, for vim hints and agents.
- `plugins/examples/`: example plugins.
- `brand/`: the app icon and the Windows installer's pictures, built in rather than loaded. `Meta/packaging/brand.py`
  draws them.

Each directory is added with the first file it holds.
