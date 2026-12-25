// rules: unstableApiUsage, floatingEffect, globalDate
declare const env: { [key: string]: string | undefined }
delete env.FOO
delete (env["BAR"])
Date.now()
export {}
