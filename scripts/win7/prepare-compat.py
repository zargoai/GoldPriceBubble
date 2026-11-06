"""Generate isolated, version-checked dependency patches for the Win7 build."""
import hashlib
import json
import pathlib
import shutil
import subprocess

root = pathlib.Path(__file__).resolve().parents[2]
tauri = root / 'src-tauri'
metadata = json.loads(subprocess.check_output([
    'cargo', 'metadata', '--manifest-path', str(tauri / 'Cargo.toml'),
    '--locked', '--format-version', '1'], text=True))
vendor = tauri / '.win7' / 'vendor'

def copy_crate(name, version):
    package = next(p for p in metadata['packages'] if p['name'] == name and p['version'] == version)
    source = pathlib.Path(package['manifest_path']).parent
    destination = vendor / f'{name}-{version}'
    shutil.copytree(source, destination, dirs_exist_ok=True)
    return destination

def replace(path, before, after):
    source = path.read_text(encoding='utf-8')
    if source.count(before) != 1:
        raise RuntimeError(f'Unexpected upstream content: {path}: {before}')
    path.write_text(source.replace(before, after), encoding='utf-8')

loader = copy_crate('webview2-com-sys', '0.39.1')
legacy = vendor / 'webview2-com-sys' / 'x64' / 'WebView2LoaderStatic.lib'
if hashlib.sha256(legacy.read_bytes()).hexdigest() != '1d8977604839607a0d1563a305862ca31412469dbd88d7652bf42dcbef1dbaef':
    raise RuntimeError('Verified Win7 WebView2 loader is missing; run prepare-webview2-loader.ps1')
shutil.copy2(legacy, loader / 'x64' / legacy.name)

core = copy_crate('windows-core', '0.62.2')
for name in ['CoTaskMemAlloc', 'CoTaskMemFree']:
    replace(core / 'src/imp/bindings.rs', f'"combase.dll" "system" fn {name}', f'"ole32.dll" "system" fn {name}')
replace(core / 'src/imp/marshaler.rs', '"combase.dll"', '"ole32.dll"')

wry = copy_crate('wry', '0.57.1')
replace(wry / 'src/webview2/mod.rs',
        'let options = CoreWebView2EnvironmentOptions::default();',
        'let options = CoreWebView2EnvironmentOptions::default();\n'
        '    unsafe { options.set_target_compatible_browser_version("109.0.1518.78".into()); }')

patches = {'webview2-com-sys': loader, 'windows-core': core, 'wry': wry}
windows = copy_crate('windows', '0.62.2')
for name in ['CoTaskMemAlloc', 'CoTaskMemFree', 'CoCreateFreeThreadedMarshaler']:
    replace(windows / 'src/Windows/Win32/System/Com/mod.rs',
            f'"combase.dll" "system" fn {name}', f'"ole32.dll" "system" fn {name}')
patches['windows'] = windows
runtime = copy_crate('static_vcruntime', '3.0.0')
replace(runtime / 'src/lib.rs', 'pub fn metabuild() {',
        'pub fn metabuild() {\n'
        '    if env::var("CARGO_CFG_TARGET_VENDOR").as_deref() == Ok("win7") { return; }')
patches['static_vcruntime'] = runtime
package = next(p for p in metadata['packages'] if p['name'] == 'windows_x86_64_msvc' and p['version'] == '0.48.5')
library = pathlib.Path(package['manifest_path']).parent / 'lib/windows.0.48.5.lib'
if hashlib.sha256(library.read_bytes()).hexdigest() != '6ebeba999507cb792a7220b6fe751324d05564fc8e867d5804496c6e733a4468':
    raise RuntimeError('Unexpected windows.0.48.5.lib content')
link_dir = tauri / '.win7/link-libs'
link_dir.mkdir(exist_ok=True)
shutil.copy2(library, link_dir / library.name)
config = tauri / '.win7' / 'patches.toml'
config.write_text('\n'.join(f'[patch.crates-io.{name}]\npath = {json.dumps(path.as_posix())}\n'
                            for name, path in patches.items()), encoding='utf-8')
print(f'Prepared isolated Win7 patches: {config}')
