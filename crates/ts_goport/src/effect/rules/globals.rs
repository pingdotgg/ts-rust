// Go: internal/rules/abort_controller_in_effect.go, crypto_random_uuid.go,
// global_console.go, global_date.go, global_fetch.go, global_json.go,
// global_random.go, global_timers.go, new_promise.go, process_env.go

use super::prelude::*;

/// A global of the runtime for which Effect has its own API.
struct Global {
    /// How the code uses it: a call or `new`.
    kind: SyntaxKind,
    name: &'static str,
    /// `log` of `console.log`. Empty: the global itself.
    member: &'static str,
    /// The messages for code outside of Effect and for code in it.
    messages: [&'static Message; 2],
    args: &'static [&'static str],
    /// The message is at the name, not at the whole call.
    at_name: bool,
}

const CALL: SyntaxKind = SyntaxKind::CallExpression;
const NEW: SyntaxKind = SyntaxKind::NewExpression;

const fn global(
    kind: SyntaxKind,
    [name, member]: [&'static str; 2],
    messages: [&'static Message; 2],
    args: &'static [&'static str],
) -> Global {
    Global {
        kind,
        name,
        member,
        messages,
        args,
        at_name: false,
    }
}

/// The code that a rule looks at.
#[derive(Clone, Copy, PartialEq)]
enum Code {
    All,
    Outside,
    InEffect,
    InGenerator,
}

const fn rule(
    name: &'static str,
    codes: &'static [i32],
    check: fn(&mut RuleContext<'_, '_>),
) -> Rule {
    let default_severity = Severity::Off;
    Rule {
        name,
        default_severity,
        codes,
        only: None,
        check: Check::File(check),
    }
}

static ABORT_CONTROLLER: &[Global] =
    &[global(NEW, ["AbortController", ""], [diag::AbortController_is_manually_constructed_inside_Effect_code_Use_Effect_abortSignal_for_Effect_managed_cancellation_effect_abortControllerInEffect; 2], &[])];

pub static ABORT_CONTROLLER_IN_EFFECT: Rule = Rule {
    default_severity: Severity::Suggestion,
    ..rule("abortControllerInEffect", &[377111], |ctx| {
        report(ctx, ABORT_CONTROLLER, Code::InGenerator);
    })
};

static RANDOM_UUID: &[Global] = &[global(
    CALL,
    ["crypto", "randomUUID"],
    [diag::This_code_uses_crypto_randomUUID_prefer_SecureRandom_from_effect_Slashcrypto_instead_effect_cryptoRandomUUID, diag::This_Effect_code_uses_crypto_randomUUID_prefer_SecureRandom_from_effect_Slashcrypto_instead_effect_cryptoRandomUUIDInEffect],
    &[],
)];

pub static CRYPTO_RANDOM_UUID: Rule = rule("cryptoRandomUUID", &[377078], |ctx| {
    report(ctx, RANDOM_UUID, Code::Outside)
});

pub static CRYPTO_RANDOM_UUID_IN_EFFECT: Rule =
    rule("cryptoRandomUUIDInEffect", &[377079], |ctx| {
        report(ctx, RANDOM_UUID, Code::InEffect)
    });

const fn console(method: &'static str, args: &'static [&'static str]) -> Global {
    let messages = [diag::This_code_uses_console_1_the_corresponding_Effect_logging_API_is_0_effect_globalConsole, diag::This_Effect_code_uses_console_1_logging_in_Effect_code_is_represented_through_0_effect_globalConsoleInEffect];
    global(CALL, ["console", method], messages, args)
}

static CONSOLE: &[Global] = &[
    console("log", &["Effect.log or Logger", "log"]),
    console("warn", &["Effect.logWarning or Logger", "warn"]),
    console("error", &["Effect.logError or Logger", "error"]),
    console("info", &["Effect.logInfo or Logger", "info"]),
    console("debug", &["Effect.logDebug or Logger", "debug"]),
    console("trace", &["Effect.logTrace or Logger", "trace"]),
];

pub static GLOBAL_CONSOLE: Rule = rule("globalConsole", &[377064], |ctx| {
    report(ctx, CONSOLE, Code::Outside)
});

pub static GLOBAL_CONSOLE_IN_EFFECT: Rule = rule("globalConsoleInEffect", &[377065], |ctx| {
    report(ctx, CONSOLE, Code::InEffect)
});

static DATE: &[Global] = &[
    global(CALL, ["Date", "now"], [diag::This_code_uses_Date_now_time_access_is_represented_through_Clock_from_Effect_effect_globalDate, diag::This_Effect_code_uses_Date_now_time_access_in_Effect_code_is_represented_through_Clock_from_Effect_effect_globalDateInEffect], &[]),
    global(NEW, ["Date", ""], [diag::This_code_constructs_new_Date_date_values_are_represented_through_DateTime_from_Effect_effect_globalDate, diag::This_Effect_code_constructs_new_Date_date_values_in_Effect_code_are_represented_through_DateTime_from_Effect_effect_globalDateInEffect], &[]),
];

pub static GLOBAL_DATE: Rule = rule("globalDate", &[377066, 377068], |ctx| {
    report(ctx, DATE, Code::Outside)
});

pub static GLOBAL_DATE_IN_EFFECT: Rule = rule("globalDateInEffect", &[377067, 377069], |ctx| {
    report(ctx, DATE, Code::InEffect)
});

const fn fetch(package: &'static [&'static str]) -> Global {
    let messages = [diag::This_code_uses_the_global_fetch_function_HTTP_requests_are_represented_through_HttpClient_from_0_effect_globalFetch, diag::This_Effect_code_calls_the_global_fetch_function_HTTP_requests_in_Effect_code_are_represented_through_HttpClient_from_0_effect_globalFetchInEffect];
    Global {
        at_name: true,
        ..global(CALL, ["fetch", ""], messages, package)
    }
}

static FETCH: &[Global] = &[fetch(&["effect/http"])];
static FETCH_V3: &[Global] = &[fetch(&["@effect/platform"])];

fn report_fetch(ctx: &mut RuleContext<'_, '_>, code: Code) {
    let is_v3 = ctx.tp.supported_effect_version() == EffectMajorVersion::V3;
    report(ctx, if is_v3 { FETCH_V3 } else { FETCH }, code);
}

pub static GLOBAL_FETCH: Rule = rule("globalFetch", &[377061], |ctx| {
    report_fetch(ctx, Code::Outside)
});

pub static GLOBAL_FETCH_IN_EFFECT: Rule = rule("globalFetchInEffect", &[377063], |ctx| {
    report_fetch(ctx, Code::InEffect)
});

const fn json(args: &'static [&'static str]) -> Global {
    global(CALL, ["JSON", args[0]], [diag::This_Effect_code_uses_JSON_0_which_throws_instead_of_failing_with_a_typed_error_1_effect_globalJsonInEffect; 2], args)
}

static JSON: &[Global] = &[
    json(&["parse", JSON_ADVICE]),
    json(&["stringify", JSON_ADVICE]),
];
static JSON_V3: &[Global] = &[
    json(&["parse", JSON_ADVICE_V3]),
    json(&["stringify", JSON_ADVICE_V3]),
];

const JSON_ADVICE: &str = "Use `Schema.fromJsonString(Schema.Unknown)` for unknown shapes, `Schema.fromJsonString(schema)` for known ones, or `Schema.toCodecJson(schema)` when working with JSON values instead of strings.";
const JSON_ADVICE_V3: &str = "Use `Schema.parseJson(Schema.Unknown)` for unknown shapes or `Schema.parseJson(schema)` for known ones.";

// PORT: no `globalJson` (377156), the rule for code outside of Effect.
pub static GLOBAL_JSON_IN_EFFECT: Rule = rule("globalJsonInEffect", &[377157], |ctx| {
    let is_v3 = ctx.tp.supported_effect_version() == EffectMajorVersion::V3;
    report(ctx, if is_v3 { JSON_V3 } else { JSON }, Code::InEffect);
});

static RANDOM: &[Global] =
    &[global(CALL, ["Math", "random"], [diag::This_code_uses_Math_random_randomness_is_represented_through_the_Effect_Random_service_effect_globalRandom, diag::This_Effect_code_uses_Math_random_randomness_is_represented_through_the_Effect_Random_service_effect_globalRandomInEffect], &[])];

pub static GLOBAL_RANDOM: Rule = rule("globalRandom", &[377070], |ctx| {
    report(ctx, RANDOM, Code::Outside)
});

pub static GLOBAL_RANDOM_IN_EFFECT: Rule = rule("globalRandomInEffect", &[377071], |ctx| {
    report(ctx, RANDOM, Code::InEffect)
});

const fn timer(name: &'static str, args: &'static [&'static str]) -> Global {
    let messages = [diag::This_code_uses_1_the_corresponding_Effect_timer_API_is_0_from_Effect_effect_globalTimers, diag::This_Effect_code_uses_1_the_corresponding_timer_API_in_this_context_is_0_from_Effect_effect_globalTimersInEffect];
    global(CALL, [name, ""], messages, args)
}

static TIMERS: &[Global] = &[
    timer("setTimeout", &["Effect.sleep or Schedule", "setTimeout"]),
    timer("setInterval", &["Schedule or Effect.repeat", "setInterval"]),
];

pub static GLOBAL_TIMERS: Rule = rule("globalTimers", &[377072], |ctx| {
    report(ctx, TIMERS, Code::Outside)
});

pub static GLOBAL_TIMERS_IN_EFFECT: Rule = rule("globalTimersInEffect", &[377073], |ctx| {
    report(ctx, TIMERS, Code::InEffect)
});

static PROMISE: &[Global] = &[global(NEW, ["Promise", ""], [diag::This_code_constructs_new_Promise_prefer_Effect_APIs_such_as_Effect_async_Effect_promise_or_Effect_tryPromise_instead_of_manual_Promise_construction_effect_newPromise; 2], &[])];

pub static NEW_PROMISE: Rule = rule("newPromise", &[377080], |ctx| {
    report(ctx, PROMISE, Code::All)
});

pub static PROCESS_ENV: Rule = rule("processEnv", &[377076], |ctx| {
    report_process_env(ctx, Code::Outside, diag::This_code_reads_from_process_env_environment_configuration_is_represented_through_Config_from_Effect_effect_processEnv)
});

pub static PROCESS_ENV_IN_EFFECT: Rule = rule("processEnvInEffect", &[377077], |ctx| {
    report_process_env(ctx, Code::InEffect, diag::This_Effect_code_reads_from_process_env_environment_configuration_in_Effect_code_is_represented_through_Config_from_Effect_effect_processEnvInEffect);
});

/// Reports each use of one of the globals.
fn report(ctx: &mut RuleContext<'_, '_>, globals: &'static [Global], code: Code) {
    let symbols = globals.iter().map(|global| match global.member {
        "" => symbol_of_global(ctx.tp, global.name),
        _ => SymbolId::NIL,
    });
    let symbols: Vec<SymbolId> = symbols.collect();
    let mut all = globals.iter().zip(&symbols);
    if all.all(|(global, symbol)| global.member.is_empty() && symbol.is_nil()) {
        return;
    }
    for node in uses_of_globals(ctx.tp, ctx.source_file) {
        let kind = node.kind();
        if !globals.iter().any(|global| global.kind == kind) || !is_in(ctx.tp, node, code) {
            continue;
        }
        let name = node.expression();
        let mut used = None;
        let found = globals.iter().zip(&symbols).find(|(global, symbol)| {
            if global.kind != kind {
                return false;
            }
            if !global.member.is_empty() {
                return ctx.tp.is_global_member(name, global.name, global.member);
            }
            let used = *used.get_or_insert_with(|| global_used_by(ctx.tp, name));
            symbol.is_some() && used == **symbol
        });
        if let Some((global, _)) = found {
            let message = global.messages[usize::from(code == Code::InEffect)];
            ctx.report_node(
                if global.at_name { name } else { node },
                message,
                global.args,
            );
        }
    }
}

/// The calls and the `new` expressions of a global that is in one of the tables.
// PERF: nearly no call is one, and 20 rules ask for them.
fn uses_of_globals(tp: &mut TypeParser<'_>, sf: Node) -> List<Node> {
    if tp.global_uses.0 == sf {
        return tp.global_uses.1;
    }
    let tables = [
        ABORT_CONTROLLER,
        RANDOM_UUID,
        CONSOLE,
        DATE,
        FETCH,
        JSON,
        RANDOM,
        TIMERS,
        PROMISE,
    ];
    let mut symbols = Vec::new();
    let mut members = Vec::new();
    for global in tables.into_iter().flatten() {
        if global.member.is_empty() {
            symbols.push(symbol_of_global(tp, global.name));
        } else {
            let member = tp.global_member(global.name, global.member);
            members.push(tp.checker.get_resolved_target(member));
        }
    }
    let mut uses = Vec::new();
    for node in tp.nodes_of(sf, &[CALL, NEW]) {
        let name = node.expression();
        let member = tp.member_at_node(name);
        let member = tp.checker.get_resolved_target(member);
        if member.is_some() && members.contains(&member) || {
            let symbol = global_used_by(tp, name);
            symbol.is_some() && symbols.contains(&symbol)
        } {
            uses.push(node);
        }
    }
    let uses = List::new(&tp.checker.heap, &uses);
    tp.global_uses = (sf, uses);
    uses
}

/// Reports each `process.env.name` and `process.env[name]`.
fn report_process_env(ctx: &mut RuleContext<'_, '_>, code: Code, message: &'static Message) {
    let process = symbol_of_global(ctx.tp, "process");
    if process.is_nil() {
        return;
    }
    let kinds = &[
        SyntaxKind::PropertyAccessExpression,
        SyntaxKind::ElementAccessExpression,
    ];
    for node in ctx.tp.nodes_of(ctx.source_file, kinds) {
        let env = node.expression();
        if env.kind() == SyntaxKind::PropertyAccessExpression
            && env.name().text() == "env"
            && global_used_by(ctx.tp, env.expression()) == process
            && is_in(ctx.tp, node, code)
        {
            ctx.report_node(node, message, &[]);
        }
    }
}

fn symbol_of_global(tp: &mut TypeParser<'_>, name: &str) -> SymbolId {
    tp.checker
        .resolve_name_exported(name, Node::NIL, SymbolFlags::VALUE, false)
}

fn global_used_by(tp: &mut TypeParser<'_>, name: Node) -> SymbolId {
    let symbol = tp.aliased_symbol_at(name);
    tp.resolve_to_global_symbol(symbol)
}

fn is_in(tp: &mut TypeParser<'_>, node: Node, code: Code) -> bool {
    let effect = EffectContextFlags::IN_EFFECT;
    match code {
        Code::All => true,
        Code::Outside => !tp.get_effect_context_flags(node).intersects(effect),
        Code::InEffect => tp.get_effect_context_flags(node).intersects(effect),
        Code::InGenerator => tp.can_yield_effect(node),
    }
}
