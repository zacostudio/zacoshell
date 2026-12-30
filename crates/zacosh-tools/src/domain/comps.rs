//! 패키지 그룹 (`comps.xml`): 저장소가 함께 쓰는 패키지들을 이름 붙여 묶어 둔 것.
//!
//! 그룹(`Development Tools`)은 패키지들의 묶음이고, 환경 그룹(`Server`)은 그룹들의 묶음이다.

use std::io::{self, Read};

use super::xml::{Event, Reader};

/// 그룹에 든 패키지가 어떤 자격인가.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    /// 그룹을 설치하면 꼭 설치한다.
    Mandatory,
    /// 따로 말하지 않으면 설치한다.
    Default,
    /// `--with-optional`을 주어야 설치한다.
    Optional,
    /// 조건으로 적힌 패키지가 설치되어 있을 때만 설치한다.
    Conditional,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Member {
    pub name: String,
    pub level: Level,
    /// `Conditional`일 때의 조건 패키지.
    pub requires: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Group {
    pub id: String,
    pub name: String,
    pub description: String,
    /// 목록에 보여 주는 그룹인가.
    pub visible: bool,
    pub packages: Vec<Member>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Environment {
    pub id: String,
    pub name: String,
    pub description: String,
    /// 꼭 설치하는 그룹들의 id.
    pub groups: Vec<String>,
    /// 골라서 설치하는 그룹들의 id.
    pub options: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Comps {
    pub groups: Vec<Group>,
    pub environments: Vec<Environment>,
}

impl Comps {
    /// 다른 저장소의 것을 합친다. 같은 id의 그룹은 패키지 목록을 합친다.
    pub fn merge(&mut self, other: Comps) {
        for group in other.groups {
            match self.groups.iter_mut().find(|known| known.id == group.id) {
                Some(known) => {
                    for member in group.packages {
                        if !known.packages.iter().any(|have| have.name == member.name) {
                            known.packages.push(member);
                        }
                    }
                }
                None => self.groups.push(group),
            }
        }
        for environment in other.environments {
            match self
                .environments
                .iter_mut()
                .find(|known| known.id == environment.id)
            {
                Some(known) => {
                    for id in environment.groups {
                        if !known.groups.contains(&id) {
                            known.groups.push(id);
                        }
                    }
                    for id in environment.options {
                        if !known.options.contains(&id) {
                            known.options.push(id);
                        }
                    }
                }
                None => self.environments.push(environment),
            }
        }
    }

    pub fn group(&self, id: &str) -> Option<&Group> {
        self.groups.iter().find(|group| group.id == id)
    }
}

/// `comps.xml`을 읽는다. 다른 언어로 적은 이름과 설명(`xml:lang`)은 건너뛴다.
pub fn parse(source: impl Read) -> io::Result<Comps> {
    #[derive(PartialEq)]
    enum Within {
        Nothing,
        Group,
        Environment,
        Other,
    }
    let mut reader = Reader::new(source);
    let mut comps = Comps::default();
    let mut within = Within::Nothing;
    let mut group = Group::default();
    let mut environment = Environment::default();
    // 지금 글을 받을 칸과, 번역이라 버릴 것인가.
    let mut field = String::new();
    let mut translated = false;
    let mut member: Option<(Level, String)> = None;
    let mut optional_list = false;
    while let Some(event) = reader.next()? {
        match &event {
            Event::Start { name, empty, .. } => {
                match name.as_str() {
                    "group" if within == Within::Nothing => {
                        within = Within::Group;
                        group = Group {
                            visible: true,
                            ..Group::default()
                        };
                    }
                    "environment" if within == Within::Nothing => {
                        within = Within::Environment;
                        environment = Environment::default();
                    }
                    "category" | "langpacks" if within == Within::Nothing => {
                        within = Within::Other;
                    }
                    "grouplist" => optional_list = false,
                    "optionlist" => optional_list = true,
                    "packagereq" => {
                        let level = match event.attribute("type") {
                            Some("mandatory") => Level::Mandatory,
                            Some("optional") => Level::Optional,
                            Some("conditional") => Level::Conditional,
                            _ => Level::Default,
                        };
                        member = Some((
                            level,
                            event.attribute("requires").unwrap_or_default().to_string(),
                        ));
                    }
                    _ => {}
                }
                translated = event.attribute("xml:lang").is_some();
                field = if *empty { String::new() } else { name.clone() };
            }
            Event::Text(text) if !translated => {
                let text = text.trim();
                match (&within, field.as_str()) {
                    (Within::Group, "id") => group.id = text.to_string(),
                    (Within::Group, "name") => group.name = text.to_string(),
                    (Within::Group, "description") => group.description = text.to_string(),
                    (Within::Group, "uservisible") => group.visible = text != "false",
                    (Within::Group, "packagereq") => {
                        if let Some((level, requires)) = member.take() {
                            group.packages.push(Member {
                                name: text.to_string(),
                                level,
                                requires,
                            });
                        }
                    }
                    (Within::Environment, "id") => environment.id = text.to_string(),
                    (Within::Environment, "name") => environment.name = text.to_string(),
                    (Within::Environment, "description") => {
                        environment.description = text.to_string();
                    }
                    (Within::Environment, "groupid") => {
                        if optional_list {
                            environment.options.push(text.to_string());
                        } else {
                            environment.groups.push(text.to_string());
                        }
                    }
                    _ => {}
                }
            }
            Event::Text(_) => {}
            Event::End(name) => {
                field.clear();
                translated = false;
                match name.as_str() {
                    "group" if within == Within::Group => {
                        within = Within::Nothing;
                        if !group.id.is_empty() {
                            comps.groups.push(std::mem::take(&mut group));
                        }
                    }
                    "environment" if within == Within::Environment => {
                        within = Within::Nothing;
                        if !environment.id.is_empty() {
                            comps.environments.push(std::mem::take(&mut environment));
                        }
                    }
                    "category" | "langpacks" if within == Within::Other => {
                        within = Within::Nothing;
                    }
                    _ => {}
                }
            }
        }
    }
    Ok(comps)
}

#[cfg(test)]
mod tests {
    use super::*;

    const COMPS: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE comps PUBLIC "-//Red Hat, Inc.//DTD Comps info//EN" "comps.dtd">
<comps>
  <group>
    <id>development</id>
    <name>Development Tools</name>
    <name xml:lang="ko">개발 도구</name>
    <description>A basic development environment.</description>
    <description xml:lang="ko">기본 개발 환경.</description>
    <default>false</default>
    <uservisible>true</uservisible>
    <packagelist>
      <packagereq type="mandatory">gcc</packagereq>
      <packagereq type="default">make</packagereq>
      <packagereq type="optional">cmake</packagereq>
      <packagereq type="conditional" requires="ruby">rubygem-abrt</packagereq>
    </packagelist>
  </group>
  <group>
    <id>core</id>
    <name>Core</name>
    <description>Smallest possible installation</description>
    <uservisible>false</uservisible>
    <packagelist>
      <packagereq type="mandatory">bash</packagereq>
    </packagelist>
  </group>
  <environment>
    <id>minimal-environment</id>
    <name>Minimal Install</name>
    <description>Basic functionality.</description>
    <display_order>3</display_order>
    <grouplist>
      <groupid>core</groupid>
    </grouplist>
    <optionlist>
      <groupid>development</groupid>
    </optionlist>
  </environment>
  <category>
    <id>apps</id>
    <name>Applications</name>
    <grouplist><groupid>development</groupid></grouplist>
  </category>
</comps>
"#;

    #[test]
    fn groups_and_environments_are_read() {
        let comps = parse(COMPS.as_bytes()).unwrap();
        assert_eq!(comps.groups.len(), 2);
        let group = comps.group("development").unwrap();
        assert_eq!(group.name, "Development Tools");
        assert_eq!(group.description, "A basic development environment.");
        assert!(group.visible);
        let levels: Vec<(&str, Level)> = group
            .packages
            .iter()
            .map(|member| (member.name.as_str(), member.level))
            .collect();
        assert_eq!(
            levels,
            [
                ("gcc", Level::Mandatory),
                ("make", Level::Default),
                ("cmake", Level::Optional),
                ("rubygem-abrt", Level::Conditional),
            ]
        );
        assert_eq!(group.packages[3].requires, "ruby");
        assert!(!comps.group("core").unwrap().visible);
        assert_eq!(comps.environments.len(), 1);
        let environment = &comps.environments[0];
        assert_eq!(environment.name, "Minimal Install");
        assert_eq!(environment.groups, ["core"]);
        assert_eq!(environment.options, ["development"]);
    }

    #[test]
    fn the_same_group_from_two_repositories_is_joined() {
        let mut comps = parse(COMPS.as_bytes()).unwrap();
        let more = COMPS.replace(">gcc<", ">gdb<");
        comps.merge(parse(more.as_bytes()).unwrap());
        assert_eq!(comps.groups.len(), 2);
        let names: Vec<&str> = comps
            .group("development")
            .unwrap()
            .packages
            .iter()
            .map(|member| member.name.as_str())
            .collect();
        assert_eq!(names, ["gcc", "make", "cmake", "rubygem-abrt", "gdb"]);
        assert_eq!(comps.environments.len(), 1);
    }
}
