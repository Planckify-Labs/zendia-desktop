# Zendia's icons

Written by `Meta/icons/build.py` from the drawings in `Meta/icons/` (`interface.py` for interface meanings,
`spaces.py` for the icons people pick for a space). Do not edit these files: change the drawing and run the script.
How they are designed and used is in `Documentation/IconGuide.md`.

- `ui/<size>/<meaning>.svg`: one file per meaning at 12, 16, 20 and 32px, each on its own pixel grid.
- `spaces/<size>/<name>.svg`: the space set, the same way.

Each file is a list of layers (`primary`, `secondary`, `front`, `cut`, `hole`; areas, or centre lines with round
caps) that `UI/Freya/src/ui/kit/icon_set.rs` draws with Skia. The files also render on their own: gaps and cut-outs
are written as masks.

BSD-2-Clause, like the rest of Zendia.
