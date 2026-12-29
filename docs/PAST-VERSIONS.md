# "Past versions" in COSMIC Files

`cosmic-ext-canopus --path FILE...` opens Canopus at the versions of that file. For a folder it opens the folder. For
several it opens the folder that holds them all, in one window.

COSMIC Files offers this on right-click as a custom action. Canopus adds it when backups are turned on for the first
time, and Settings has a switch for it (`src/files_menu.rs`). The entry is one item of the list in
`~/.config/cosmic/com.system76.CosmicFiles/v1/context_actions`:

```ron
(
    name: "Past versions",
    confirm: false,
    selection: Any,
    steps: ["cosmic-ext-canopus --path %F"],
),
```

- `%F` hands all picked files to one window. `%f` would start one window per file.
- The other entries are the person's. The list is edited as text, so their entries, comments and fields this app does not
  know stay as they are. A file that is not a list is left alone.
- An entry is this app's when every step of it starts `cosmic-ext-canopus --path`, whatever its name.
- While the person has no list of their own, the system's (`/usr/share/cosmic/...`) is the one added to.
- A running COSMIC Files takes the change at once: it watches the folder of its settings (`Config::subscription`, a file
  watch).
- Each start opens a window of its own, beside one that is open.
