//! The prompt for the Windows product key, which the server sends when a
//! program activates Windows.
//!
//! `docs/architecture/server.md#registration` holds the wire form, and
//! `docs/architecture/activation.md` the rules of the key. No error here holds
//! the key.

use deployarr_core::action::BuiltinAction;
use deployarr_core::form::Pattern;
use deployarr_core::non_empty::NonEmpty;
use deployarr_core::program::{Instr, Program};
use deployarr_core::prompt::{Answers, PromptField, PromptSpec};

/// The secret variable that holds the key.
pub const PRODUCT_KEY_VAR: &str = "ProductKey";

/// The key of the prompt's one field. A field's key takes no upper-case
/// letter, so it differs from the variable's name.
const FIELD: &str = "product_key";

/// 25 letters and digits in five groups of five.
const PATTERN: &str = "[A-Za-z0-9]{5}(-[A-Za-z0-9]{5}){4}";
const MAX_LEN: u32 = 29;

/// Why a registration's answers give no product key.
#[derive(Debug)]
pub enum Refused {
    /// They hold no key, or one that its field refuses. `error` then says
    /// why.
    Ask {
        spec: PromptSpec,
        error: Option<String>,
    },
    /// They answer a field that the PC's prompt does not have.
    UnknownField,
}

/// The product key that `answers` hold for `program`, or `None` when the
/// program does not activate Windows and so has no prompt.
pub fn typed<'a>(program: &Program, answers: &'a Answers) -> Result<Option<&'a str>, Refused> {
    let spec = activates(program).then(prompt);
    let fields = spec.as_ref().map_or(&[][..], PromptSpec::fields);
    if answers
        .0
        .keys()
        .any(|key| fields.iter().all(|field| field.key != *key))
    {
        return Err(Refused::UnknownField);
    }
    let Some(spec) = spec else {
        return Ok(None);
    };
    let field = &spec.fields()[0];
    let error = match answers.0.get(&field.key) {
        None => None,
        Some(key) => match field.check(key) {
            Ok(()) => return Ok(Some(key)),
            Err(error) => Some(error),
        },
    };
    Err(Refused::Ask { spec, error })
}

/// Whether `program` has an `activate_windows` step. The compiler drops a
/// disabled step.
fn activates(program: &Program) -> bool {
    program.instrs().iter().any(|instr| {
        matches!(
            instr,
            Instr::Exec {
                action: BuiltinAction::ActivateWindows { .. },
                ..
            }
        )
    })
}

/// The field is not `secret`, so the technician can compare the typed key with
/// the sticker.
fn prompt() -> PromptSpec {
    let field = PromptField {
        key: FIELD.parse().expect("a valid field key"),
        label: "Type the product key from the PC's sticker, with a - between its five groups"
            .to_owned(),
        pattern: Some(Pattern::new(PATTERN).expect("a valid pattern")),
        max_len: MAX_LEN.try_into().expect("a length above 0"),
        secret: false,
    };
    PromptSpec::new(
        "product-key".parse().expect("a valid prompt ID"),
        "Windows product key".to_owned(),
        NonEmpty::try_from(vec![field]).expect("one field"),
    )
    .expect("one field has no duplicate key")
}
