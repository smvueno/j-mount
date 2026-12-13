# Third-party notices

J-MOUNT is built on the work of others. This file lists what it contains or is built from.

## rclone (shipped inside the app)

The J-MOUNT app contains `rclone` and runs it to do all the talking to your storage. It is built from the
official source of one release with two small changes of ours: macOS's `._` files stay on the Mac, and deletions are
noted for the history
(in [patches/](patches/rclone-appledouble.patch), explained in
[docs/rclone-build.md](docs/rclone-build.md)). It is not an official rclone release, and J-MOUNT is not
affiliated with or endorsed by the rclone project.
Source and licence: https://github.com/rclone/rclone

The rclone inside J-MOUNT, including our changes to it in patches/, stays under rclone's own MIT licence below. The Commons Clause in J-MOUNT's
[LICENSE](LICENSE) covers J-MOUNT itself, not rclone.

rclone is licensed under the MIT licence. Text taken from https://github.com/rclone/rclone/blob/master/COPYING:

```
Copyright (C) 2012 by Nick Craig-Wood http://www.craig-wood.com/nick/

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in
all copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
THE SOFTWARE.
```

rclone itself includes many Go libraries under their own licences; they are listed in rclone's own
documentation and source at the address above.

## Rust crates (compiled into the app)

Direct dependencies from `app/j-mount/src-tauri/Cargo.toml`. Their own dependencies bring further crates,
all under permissive licences; `cargo tree` lists them.

| Crate | Licence |
|---|---|
| tauri, tauri-build | MIT or Apache-2.0 |
| tauri-plugin-autostart | MIT or Apache-2.0 |
| tauri-plugin-single-instance | MIT or Apache-2.0 |
| tauri-plugin-deep-link | MIT or Apache-2.0 |
| tauri-plugin-notification | MIT or Apache-2.0 |
| tauri-plugin-positioner | MIT or Apache-2.0 |
| tauri-plugin-dialog | MIT or Apache-2.0 |
| serde, serde_json | MIT or Apache-2.0 |
| ureq | MIT or Apache-2.0 |
| libc | MIT or Apache-2.0 |
| regex | MIT or Apache-2.0 |
| unicode-normalization | MIT or Apache-2.0 |

The licences above are those the crates declare as far as the author knows; check each crate on
https://crates.io before a release (TODO: generate a full list with `cargo license` or `cargo about`).

## Other

- Tauri (https://tauri.app) supplies the app shell. The app windows run in the web view that macOS provides.
- The Finder extension and the small file reader are written in Swift and use only Apple's own frameworks.
