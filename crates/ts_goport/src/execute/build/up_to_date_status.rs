use crate::frontend::prelude::*;
use std::time::SystemTime;

// This file ports execute/build/uptodatestatus.go.
// PORT: Go `time.Time` is `Option<SystemTime>`; `None` is the Go zero time,
// as in `vfs::Fs::chtimes`. `Option` orders `None` first, so Go `After`,
// `Before` and `IsZero` are `>`, `<` and `is_none()`.

// Go: build/uptodatestatus.go:9 upToDateStatusType
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u16)]
pub enum UpToDateStatusType {
    // Errors:

    // config file was not found
    ConfigFileNotFound,
    // found errors during build
    BuildErrors,
    // did not build because upstream project has errors - and we have option to stop build on upstream errors
    UpstreamErrors,

    // Its all good, no work to do
    UpToDate,

    // Pseudo-builds - touch timestamps, no actual build:

    // The project appears out of date because its upstream inputs are newer than its outputs,
    // but all of its outputs are actually newer than the previous identical outputs of its (.d.ts) inputs.
    // This means we can Pseudo-build (just touch timestamps), as if we had actually built this project.
    UpToDateWithUpstreamTypes,
    // The project appears up to date and even though input file changed, its text didnt so just need to update timestamps
    UpToDateWithInputFileText,

    // Needs build:

    // input file is missing
    InputFileMissing,
    // output file is missing
    OutputMissing,
    // input file is newer than output file
    InputFileNewer,
    // build info is out of date as we need to emit some files
    OutOfDateBuildInfoWithPendingEmit,
    // build info indicates that project has errors and they need to be reported
    OutOfDateBuildInfoWithErrors,
    // build info options indicate there is work to do based on changes in options
    OutOfDateOptions,
    // file was root when built but not any more
    OutOfDateRoots,
    // buildInfo.version mismatch with current ts version
    TsVersionOutputOfDate,
    // build because --force was specified
    ForceBuild,

    // solution file
    Solution,
}

// Go: build/uptodatestatus.go:63 fileAndTime
#[derive(Default)]
pub struct FileAndTime {
    pub file: String,
    pub time: Option<SystemTime>,
}

/// The Go type of `upToDateStatus.data`, and the fields of `UpToDateStatus`
/// that hold it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum StatusData {
    Nil,
    /// A `string`: `output`.
    FileName,
    // Go: build/uptodatestatus.go:58 inputOutputName
    InputOutputName,
    // Go: build/uptodatestatus.go:68 inputOutputFileAndTime
    /// `input` is a file with a time, `input_time`.
    // PORT: nothing reads the time of the output.
    InputOutputFileAndTime,
    // Go: build/uptodatestatus.go:73 upstreamErrors
    /// `input` is its `ref`, and `ref_has_upstream_errors`.
    UpstreamErrors,
}

// Go: build/uptodatestatus.go:78 upToDateStatus
// PORT: Go `data any` is nil, a `string` or a pointer to a struct with two
// files at most. Here the files are fields of the status.
pub struct UpToDateStatus {
    pub kind: UpToDateStatusType,
    pub data: StatusData,
    pub input: String,
    pub input_time: Option<SystemTime>,
    pub output: String,
    pub ref_has_upstream_errors: bool,
}

impl UpToDateStatus {
    // PORT: Go `&upToDateStatus{kind: k}` with nil data.
    pub fn new(kind: UpToDateStatusType) -> Self {
        Self::with_data(kind, StatusData::Nil, "", "")
    }

    /// Go `&upToDateStatus{kind: kind, data: file}`.
    pub fn of_file(kind: UpToDateStatusType, file: &str) -> Self {
        Self::with_data(kind, StatusData::FileName, "", file)
    }

    /// Go `&upToDateStatus{kind: kind, data: &inputOutputName{input, output}}`.
    pub fn of_files(kind: UpToDateStatusType, input: &str, output: &str) -> Self {
        Self::with_data(kind, StatusData::InputOutputName, input, output)
    }

    // PORT: Go `&upToDateStatus{kind: k, data: d}`.
    #[inline(never)]
    pub fn with_data(
        kind: UpToDateStatusType,
        data: StatusData,
        input: &str,
        output: &str,
    ) -> Self {
        UpToDateStatus {
            kind,
            data,
            input: input.to_string(),
            input_time: None,
            output: output.to_string(),
            ref_has_upstream_errors: false,
        }
    }

    // Go: build/uptodatestatus.go:83 (*upToDateStatus).isError
    pub fn is_error(&self) -> bool {
        matches!(
            self.kind,
            UpToDateStatusType::ConfigFileNotFound
                | UpToDateStatusType::BuildErrors
                | UpToDateStatusType::UpstreamErrors
        )
    }

    // Go: build/uptodatestatus.go:94 (*upToDateStatus).isPseudoBuild
    pub fn is_pseudo_build(&self) -> bool {
        matches!(
            self.kind,
            UpToDateStatusType::UpToDateWithUpstreamTypes
                | UpToDateStatusType::UpToDateWithInputFileText
        )
    }

    // Go: build/uptodatestatus.go:120 (*upToDateStatus).oldestOutputFileName
    // PORT: `output` is the output of each data that Go tests here
    // (`inputOutputFileAndTime`, `inputOutputName` and the `string`).
    pub fn oldest_output_file_name(&self) -> &str {
        if !self.is_pseudo_build() && self.kind != UpToDateStatusType::UpToDate {
            crate::go_panic!("only valid for up to date status of pseudo-build or up to date");
        }
        assert!(
            self.data != StatusData::Nil,
            "interface conversion: data is not string"
        );
        &self.output
    }
}
