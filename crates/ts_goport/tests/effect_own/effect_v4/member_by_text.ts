// rules: globalConsole, globalDate
const console2 = console
console["log"]("a")
console2["warn"]("b")
Date["now"]()
declare const key: "log"
console[key]("c")
export {}
