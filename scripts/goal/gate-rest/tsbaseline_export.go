// Gives typesymdump.go the private walker of this package. setup.sh adds the file to Go's internal/testutil/tsbaseline.
package tsbaseline

import (
	"github.com/microsoft/TypeScript/tsc/internal/compiler"
	"github.com/microsoft/TypeScript/tsc/internal/testutil/harnessutil"
)

type Walker struct{ walker *typeWriterWalker }

func NewWalker(program compiler.ProgramLike, hadErrors bool) Walker {
	return Walker{newTypeWriterWalker(program, hadErrors)}
}

func (w Walker) Baseline(file *harnessutil.TestFile, header string, isSymbol bool) string {
	return generateBaseline([]*harnessutil.TestFile{file}, w.walker, header, isSymbol)
}
