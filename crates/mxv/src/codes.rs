//! The lists of failure codes that the tests pass to crumbkit-test's
//! checks, one for each group of commands.

use crumbkit::Code;

use crate::needed::NEEDS_UNREACHABLE;
use crate::{archive, definition, exec, failures, needs, proxy, run_failures, source};

/// Every failure code of `mxv archive`, `mxv restore` and `mxv remove
/// --archived`, which the tests pass to crumbkit-test's codes, recovery and
/// twin checks beside [`CODES`].
#[doc(hidden)]
pub const ARCHIVE_CODES: &[Code<'static>] = archive::ArchiveFailure::CODES;

/// Every failure code of the workspace verbs, which the tests pass to
/// crumbkit-test's codes, recovery and twin checks.
#[doc(hidden)]
pub const CODES: &[Code<'static>] = failures::CODES;

/// Every failure code that only `mxv needs` has, which the tests pass to
/// crumbkit-test's codes, recovery and twin checks beside [`CODES`].
#[doc(hidden)]
pub const NEEDS_CODES: &[Code<'static>] = needs::NeedsFailure::CODES;

/// Every failure code that only `mxv add --needed` has, which the tests
/// pass to crumbkit-test's codes, recovery and twin checks beside [`CODES`].
#[doc(hidden)]
pub const NEEDED_CODES: &[Code<'static>] = &[NEEDS_UNREACHABLE];

/// Every failure code of the `mxv proxy` commands and of the warnings that
/// the lifecycle verbs print, which the tests pass to crumbkit-test's
/// codes, recovery and twin checks beside [`CODES`].
#[doc(hidden)]
pub const PROXY_CODES: &[Code<'static>] = proxy::CODES;

/// Every failure code that only `mxv definition` has, which the tests pass
/// to crumbkit-test's codes, recovery and twin checks beside [`CODES`].
#[doc(hidden)]
pub const DEFINITION_CODES: &[Code<'static>] = definition::DefinitionFailure::CODES;

/// Every failure code of a repository that a caller names by a folder inside a
/// checkout, which the tests pass to crumbkit-test's codes, recovery and twin checks
/// beside [`CODES`].
#[doc(hidden)]
pub const SOURCE_CODES: &[Code<'static>] = source::SourceFailure::CODES;

/// Every failure code of the process verbs, which the tests pass to
/// crumbkit-test's codes, recovery and twin checks beside [`CODES`].
#[doc(hidden)]
pub const RUN_CODES: &[Code<'static>] = run_failures::CODES;

/// Every failure code of the failures that only `mxv exec` has, and the
/// usage code of its refusal of `--json`, which the tests can pass to
/// crumbkit-test's codes, recovery and twin checks beside [`RUN_CODES`].
#[doc(hidden)]
pub const EXEC_CODES: &[Code<'static>] = exec::ExecFailure::CODES;
