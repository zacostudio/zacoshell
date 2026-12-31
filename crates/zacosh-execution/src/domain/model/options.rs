//! 쉘 옵션: `set -o`의 옵션과 `shopt`의 옵션.
//!
//! bash가 아는 이름은 모두 받아 두고 켜고 끌 수 있지만, 동작에 반영되는 것은 일부다.
//! 반영되는 것은 `docs/implementation-plan.md`에 적어 둔다.

/// `set -o`의 옵션: 이름, 한 글자 플래그, 기본값. bash가 `set -o`로 보여 주는 순서다.
const SET_OPTIONS: &[(&str, Option<char>, bool)] = &[
    ("allexport", Some('a'), false),
    ("braceexpand", Some('B'), true),
    ("emacs", None, false),
    ("errexit", Some('e'), false),
    ("errtrace", Some('E'), false),
    ("functrace", Some('T'), false),
    ("hashall", Some('h'), true),
    ("histexpand", Some('H'), false),
    ("history", None, false),
    ("igncr", None, false),
    ("ignoreeof", None, false),
    ("interactive-comments", None, true),
    ("keyword", Some('k'), false),
    ("monitor", Some('m'), false),
    ("noclobber", Some('C'), false),
    ("noexec", Some('n'), false),
    ("noglob", Some('f'), false),
    ("nolog", None, false),
    ("notify", Some('b'), false),
    ("nounset", Some('u'), false),
    ("onecmd", Some('t'), false),
    ("physical", Some('P'), false),
    ("pipefail", None, false),
    ("posix", None, false),
    ("privileged", Some('p'), false),
    ("verbose", Some('v'), false),
    ("vi", None, false),
    ("xtrace", Some('x'), false),
];

/// `$-`에 플래그가 나오는 순서.
const FLAG_ORDER: &str = "abefhkmnptuvxBCEHPT";

/// `shopt`의 옵션: 이름과 기본값. bash가 `shopt`로 보여 주는 순서다.
const SHOPT_OPTIONS: &[(&str, bool)] = &[
    ("array_expand_once", false),
    ("assoc_expand_once", false),
    ("autocd", false),
    ("bash_source_fullpath", false),
    ("cdable_vars", false),
    ("cdspell", false),
    ("checkhash", false),
    ("checkjobs", false),
    ("checkwinsize", true),
    ("cmdhist", true),
    ("complete_fullquote", true),
    ("direxpand", false),
    ("dirspell", false),
    ("dotglob", false),
    ("execfail", false),
    ("expand_aliases", false),
    ("extdebug", false),
    ("extglob", false),
    ("extquote", true),
    ("failglob", false),
    ("force_fignore", true),
    ("globasciiranges", true),
    ("globskipdots", true),
    ("globstar", false),
    ("gnu_errfmt", false),
    ("histappend", false),
    ("histreedit", false),
    ("histverify", false),
    ("hostcomplete", true),
    ("huponexit", false),
    ("inherit_errexit", false),
    ("interactive_comments", true),
    ("lastpipe", false),
    ("lithist", false),
    ("localvar_inherit", false),
    ("localvar_unset", false),
    ("login_shell", false),
    ("mailwarn", false),
    ("no_empty_cmd_completion", false),
    ("nocaseglob", false),
    ("nocasematch", false),
    ("noexpand_translation", false),
    ("nullglob", false),
    ("patsub_replacement", true),
    ("progcomp", true),
    ("progcomp_alias", false),
    ("promptvars", true),
    ("restricted_shell", false),
    ("shift_verbose", false),
    ("sourcepath", true),
    ("varredir_close", false),
    ("xpg_echo", false),
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellOptions {
    set: Vec<bool>,
    shopt: Vec<bool>,
}

impl Default for ShellOptions {
    fn default() -> Self {
        Self {
            set: SET_OPTIONS.iter().map(|option| option.2).collect(),
            shopt: SHOPT_OPTIONS.iter().map(|option| option.1).collect(),
        }
    }
}

impl ShellOptions {
    /// 새 프로세스에 넘기려고 싼다.
    pub fn pack(&self, packer: &mut zacosh_kernel::domain::pack::Packer) {
        let Self { set, shopt } = self;
        packer.list(set, |packer, on| packer.flag(*on));
        packer.list(shopt, |packer, on| packer.flag(*on));
    }

    /// [`Self::pack`]이 싼 것을 푼다. 옵션의 수가 이 쉘의 것과 다르면 `None`이다.
    pub fn unpack(unpacker: &mut zacosh_kernel::domain::pack::Unpacker<'_>) -> Option<Self> {
        let set = unpacker.list(|unpacker| unpacker.flag())?;
        let shopt = unpacker.list(|unpacker| unpacker.flag())?;
        (set.len() == SET_OPTIONS.len() && shopt.len() == SHOPT_OPTIONS.len())
            .then_some(Self { set, shopt })
    }

    /// `set -o` 옵션이 켜져 있는가. 모르는 이름은 꺼진 것으로 본다.
    pub fn enabled(&self, name: &str) -> bool {
        SET_OPTIONS
            .iter()
            .position(|option| option.0 == name)
            .is_some_and(|index| self.set[index])
    }

    /// `set -o` 옵션을 켜거나 끈다. 모르는 이름이면 거짓을 돌려준다.
    pub fn set(&mut self, name: &str, on: bool) -> bool {
        match SET_OPTIONS.iter().position(|option| option.0 == name) {
            Some(index) => {
                self.set[index] = on;
                true
            }
            None => false,
        }
    }

    /// 한 글자 플래그(`-e`의 `e`)에 해당하는 옵션 이름.
    pub fn name_of_flag(flag: char) -> Option<&'static str> {
        SET_OPTIONS
            .iter()
            .find(|option| option.1 == Some(flag))
            .map(|option| option.0)
    }

    /// `$-`의 값에서 쉘 옵션에 해당하는 부분.
    pub fn flags(&self) -> String {
        FLAG_ORDER
            .chars()
            .filter(|flag| Self::name_of_flag(*flag).is_some_and(|name| self.enabled(name)))
            .collect()
    }

    /// `set -o` 옵션 전부와 그 상태.
    pub fn set_options(&self) -> impl Iterator<Item = (&'static str, bool)> + '_ {
        SET_OPTIONS
            .iter()
            .zip(&self.set)
            .map(|(option, on)| (option.0, *on))
    }

    /// `shopt` 옵션이 켜져 있는가. 모르는 이름은 꺼진 것으로 본다.
    pub fn shopt_enabled(&self, name: &str) -> bool {
        self.shopt(name).unwrap_or(false)
    }

    /// `shopt` 옵션의 상태. 모르는 이름이면 `None`이다.
    pub fn shopt(&self, name: &str) -> Option<bool> {
        SHOPT_OPTIONS
            .iter()
            .position(|option| option.0 == name)
            .map(|index| self.shopt[index])
    }

    /// `shopt` 옵션을 켜거나 끈다. 모르는 이름이면 거짓을 돌려준다.
    pub fn set_shopt(&mut self, name: &str, on: bool) -> bool {
        match SHOPT_OPTIONS.iter().position(|option| option.0 == name) {
            Some(index) => {
                self.shopt[index] = on;
                true
            }
            None => false,
        }
    }

    /// `shopt` 옵션 전부와 그 상태.
    pub fn shopt_options(&self) -> impl Iterator<Item = (&'static str, bool)> + '_ {
        SHOPT_OPTIONS
            .iter()
            .zip(&self.shopt)
            .map(|(option, on)| (option.0, *on))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_are_switched_by_name_and_shown_as_flags() {
        let mut options = ShellOptions::default();
        assert_eq!(options.flags(), "hB");
        assert!(options.set("errexit", true));
        assert!(options.set(ShellOptions::name_of_flag('u').unwrap(), true));
        assert!(options.set("pipefail", true));
        assert_eq!(options.flags(), "ehuB");
        assert!(options.enabled("pipefail"));
        assert!(!options.set("nope", true));
        assert!(!options.enabled("nope"));
    }

    #[test]
    fn shopt_options_are_separate() {
        let mut options = ShellOptions::default();
        assert_eq!(options.shopt("nullglob"), Some(false));
        assert!(options.set_shopt("nullglob", true));
        assert!(options.shopt_enabled("nullglob"));
        assert_eq!(options.shopt("errexit"), None);
        assert!(!options.set_shopt("errexit", true));
    }
}
