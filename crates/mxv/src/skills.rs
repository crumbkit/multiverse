//! mxv's embedded agent skills.

use crumbkit_skills::Skill;

/// mxv's agent skills, which `mxv skills install` writes into the agent
/// skills directories: the `mxv` skill first, which `mxv skills print`
/// prints, and the `spring-clean` skill.
pub(crate) const SKILLS: [Skill; 2] = [
    Skill::new(
        "mxv",
        env!("CARGO_PKG_VERSION"),
        include_str!("../skills/mxv/SKILL.md"),
    ),
    Skill::new(
        "mxv",
        env!("CARGO_PKG_VERSION"),
        include_str!("../skills/spring-clean/SKILL.md"),
    ),
];
