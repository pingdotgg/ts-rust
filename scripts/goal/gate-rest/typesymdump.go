// typesymdump -p TSCONFIG -o DIR: the .types and .symbols text of each file of a project, as Go writes them for its
// baseline tests. It is the Go side of our `goport_typesyms`, with the same files: `<path with ! for />.types`,
// `<path>.symbols` and `files.txt`.
//
// setup.sh builds it in the Go checkout with `go build -overlay` (the checkout is not changed). The file is in the
// package tsbaseline_dump, and tsbaseline_export.go gives it the two private functions of the package tsbaseline.
package main

import (
	"context"
	"flag"
	"fmt"
	"os"
	"path/filepath"
	"strings"

	"github.com/microsoft/TypeScript/tsc/internal/bundled"
	"github.com/microsoft/TypeScript/tsc/internal/compiler"
	"github.com/microsoft/TypeScript/tsc/internal/core"
	"github.com/microsoft/TypeScript/tsc/internal/testutil/harnessutil"
	"github.com/microsoft/TypeScript/tsc/internal/testutil/tsbaseline"
	"github.com/microsoft/TypeScript/tsc/internal/tsoptions"
	"github.com/microsoft/TypeScript/tsc/internal/tspath"
	"github.com/microsoft/TypeScript/tsc/internal/vfs/osvfs"
)

func must[T any](value T, err error) T {
	if err != nil {
		panic(err)
	}
	return value
}

func main() {
	project := flag.String("p", "tsconfig.json", "the config")
	out := flag.String("o", "", "the folder for the text files")
	flag.Parse()
	config := must(filepath.Abs(*project))
	dir := filepath.Dir(config)

	// As execute.tscCompilation and performCompilation do for `tsc -p`.
	fs := bundled.WrapFS(osvfs.FS())
	name := tspath.RootedFilePathFromPath(tspath.RootedPathFromAbsolute(config))
	key := fs.CaseSensitivity().PathKey(tspath.RootedPath(name))
	parsed, errs := tsoptions.GetParsedCommandLineOfConfigFilePath(name, key, &core.CompilerOptions{}, nil, tsoptions.NewDefaultParseConfigHost(fs), nil)
	if len(errs) > 0 {
		panic(fmt.Sprintf("%d errors in %s", len(errs), config))
	}
	program := must(compiler.NewProgram(context.Background(), compiler.ProgramOptions{
		ProgramConfig: compiler.ProgramConfig{Config: parsed},
		ProgramHosts:  compiler.ProgramHosts{Host: compiler.NewCachedFSCompilerHost(fs, bundled.LibPath(), nil, nil, nil)},
	}))
	// The check comes first: the ids of types and symbols depend on its order, and the texts on the ids.
	diagnostics := compiler.GetDiagnosticsOfAnyProgram(context.Background(), program, nil, false,
		program.GetBindDiagnostics, program.GetSemanticDiagnostics)

	var units []*harnessutil.TestFile
	var headers []string
	for _, file := range program.GetSourceFiles() {
		if program.IsSourceFileDefaultLibrary(file.PathKey()) {
			continue
		}
		units = append(units, &harnessutil.TestFile{UnitName: string(file.FileName()), Content: file.Text()})
		headers = append(headers, must(filepath.Rel(dir, string(file.FileName()))))
	}
	must(0, os.MkdirAll(*out, 0o777))
	walker := tsbaseline.NewWalker(program, len(diagnostics) > 0)
	var list strings.Builder
	for _, isSymbol := range []bool{false, true} {
		for i, unit := range units {
			text := walker.Baseline(unit, headers[i], isSymbol)
			file := strings.ReplaceAll(headers[i], "/", "!") + core.IfElse(isSymbol, ".symbols", ".types")
			must(0, os.WriteFile(filepath.Join(*out, file), []byte(text), 0o666))
		}
	}
	for _, unit := range units {
		list.WriteString(unit.UnitName + "\n")
	}
	fmt.Fprintf(&list, "hadErrorBaseline %v\n", len(diagnostics) > 0)
	must(0, os.WriteFile(filepath.Join(*out, "files.txt"), []byte(list.String()), 0o666))
	fmt.Fprintf(os.Stderr, "files %d diagnostics %d\n", len(units), len(diagnostics))
}
