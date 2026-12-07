# vendor

Third-party crates carried in this repository because the Windows 7 build needs small changes to them.
Each keeps its upstream licence; the dual MIT / Apache-2.0 licence of this project does not apply here.

| Directory | Upstream | Licence | Difference from upstream |
|---|---|---|---|
| `tao/` | tao 0.34.5, <https://github.com/tauri-apps/tao> | Apache-2.0 (`tao/LICENSE`) | `src/platform_impl/windows/icon.rs`: the icon AND mask is built as a WORD-aligned one-bit bitmap, which `CreateIcon` requires. |
| `tray-icon/` | tray-icon 0.21.3, <https://github.com/tauri-apps/tray-icon> | MIT or Apache-2.0 (`tray-icon/LICENSE-MIT`, `tray-icon/LICENSE-APACHE`) | `src/platform_impl/windows/icon.rs`: same change as in `tao`. |
| `webview2-com-sys/` | webview2-com-sys 0.38.2, <https://github.com/wravery/webview2-rs> | MIT (`webview2-com-sys/LICENSE`, copied from the upstream repository because the published crate does not include it) | `x64/WebView2LoaderStatic.lib` is replaced by a different build of Microsoft's static loader. No source changes. |

The `WebView2Loader*` files under `webview2-com-sys/{x64,x86,arm64}/` come from Microsoft's WebView2 SDK
and are covered by its licence: `../licenses/Microsoft-WebView2-SDK-LICENSE.txt`.
