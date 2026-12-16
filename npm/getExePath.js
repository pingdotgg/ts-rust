// lib/getExePath.js of the tsc-rs package (npm/pack.mjs --name tsc-rs). It replaces Go's
// getExePath.js, which finds `@typescript/<name>-<platform>-<arch>` from the package.json name. The
// bin launcher (lib/tsc.js), the JS API and the postinstall (lib/install.js) import it. As in Go's
// file, the caller passes the Node modules in.
//
// The native tsc is lib/tsc (lib/tsc.exe on Windows) in the platform package
// `@tsc-rs/<platform>-<arch>`. That name is fixed, not built from package.json `name`, so a copy of
// the package under another name still finds it. (An alias install, `"typescript":
// "npm:tsc-rs@<v>"`, keeps package.json `name`.) The drop-in @tsc-rs/typescript keeps Go's
// getExePath.js: its optionalDependencies install the same packages under the names that it looks for.
/** @param {import("./getExePath.d.ts").NodeModules} modules */
export default function getExePath({ fs, module, path, url }) {
    const platformPackageName = `@tsc-rs/${process.platform}-${process.arch}`;
    let exeDir;
    try {
        const packageJson = typeof import.meta.resolve === "function"
            ? url.fileURLToPath(import.meta.resolve(`${platformPackageName}/package.json`))
            : module.createRequire(import.meta.url).resolve(`${platformPackageName}/package.json`);
        exeDir = path.join(path.dirname(packageJson), "lib");
    }
    catch {
        throw new Error(`Unable to resolve ${platformPackageName}. Either your platform is unsupported, or you are missing the package on disk.`);
    }
    let exe = path.join(exeDir, process.platform === "win32" ? "tsc.exe" : "tsc");
    // As Go's getExePath: a Windows path of 248 characters or more needs the long-path prefix.
    if (process.platform === "win32" && exe.length >= 248) {
        exe = "\\\\?\\" + exe;
    }
    if (!fs.existsSync(exe)) {
        throw new Error(`Executable not found: ${exe}`);
    }
    return exe;
}
