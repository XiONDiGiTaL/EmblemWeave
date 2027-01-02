//! Offline reference data for Fire Emblem: Fortune's Weave.
//!
//! Facts are normalized from public guide tables (Game8's Fortune's Weave
//! wiki) and the fefw decompilation. Guide prose and images are not copied.
//! Every table names its source; entries with missing facts leave them empty
//! rather than filling gaps with guesses. Nothing in this module is needed to
//! read or write a save: names come from the user's own game data.

use serde::Serialize;
use std::sync::OnceLock;

/// Where a reference table comes from, with the date the facts were read.
#[derive(Debug, Clone, Copy, Serialize)]
pub struct Source {
    pub id: &'static str,
    pub name: &'static str,
    pub url: &'static str,
    pub used_for: &'static str,
    pub retrieved: &'static str,
}

pub const SOURCES: &[Source] = &[
    Source {
        id: "game8",
        name: "Game8 — Fire Emblem: Fortune's Weave wiki",
        url: "https://game8.co/games/Fire-Emblem-Fortunes-Weave",
        used_for: "Class tiers and requirements, character availability, Likes and Interests, route chapter counts. Facts were normalized into the tables below; no article text or images are included.",
        retrieved: "2026-12-27",
    },
    Source {
        id: "fefw",
        name: "vexcited/fefw decompilation",
        url: "https://github.com/vexcited/fefw",
        used_for: "Save chunk architecture, GameModeData fields, UnitItem layout and confidence wording. The project is behavior-verified, not byte-matched, so its layouts are treated as supporting evidence until a real save agrees.",
        retrieved: "2026-12-27",
    },
];

/// One of the game's story routes or arcs.
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
pub struct RouteRef {
    /// The route code stored in a save, where one is established.
    pub code: Option<u8>,
    pub name: &'static str,
    pub lord: Option<&'static str>,
    /// Number of chapters or sections when the guide gives it.
    pub chapters: Option<u8>,
    pub note: &'static str,
}

pub const ROUTES: &[RouteRef] = &[
    RouteRef { code: Some(1), name: "Riberia Wind", lord: Some("Cai"), chapters: Some(12), note: "Part I path of Cai. The save's route code 1 matches the game's chapter_kind value Cai." },
    RouteRef { code: Some(2), name: "House Lamine", lord: Some("Dietrich"), chapters: Some(12), note: "Part I path of Dietrich. The save's route code 2 matches the game's chapter_kind value Dietrich." },
    RouteRef { code: Some(3), name: "Megaira", lord: Some("Theodora"), chapters: Some(12), note: "Part I path of Theodora. The save's route code 3 matches the game's chapter_kind value Theodora and the game's own chapter file prefix Seo." },
    RouteRef { code: Some(4), name: "Rose Tempest", lord: Some("Leda"), chapters: Some(12), note: "Part I path of Leda. The save's route code 4 matches the game's chapter_kind value Leda." },
    RouteRef { code: Some(9), name: "The Savior", lord: Some("Eshmel"), chapters: None, note: "Eshmel's story. The save's route code 9 matches the game's chapter_kind value Eshmel and the game's chapter file prefix Ism. The guide lists Chapters 1 and 2; the total is not confirmed." },
    RouteRef { code: None, name: "Prologue: Descent", lord: None, chapters: Some(1), note: "Opening chapter." },
    RouteRef { code: None, name: "Part II: War Arc", lord: None, chapters: Some(6), note: "Six chapters shared after the Part I paths." },
    RouteRef { code: None, name: "Part III: Salvation Arc", lord: None, chapters: Some(6), note: "Six sections. Recruited Part III characters join here." },
];

pub const TIERS: [&str; 5] = ["Beginner", "Specialty", "Advanced", "Master", "Divine"];

/// One class as the reference tables describe it. Requirements the guide
/// gives per class licence are in `license`, `ideal_level`, `renown_level` and
/// `unlock`; empty or zero means the guide table did not state it.
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
pub struct ClassRef {
    pub name: &'static str,
    pub tier: &'static str,
    pub license: &'static str,
    pub ideal_level: u16,
    pub renown_level: u16,
    pub unlock: &'static str,
}

const BEGINNER: &[(&str, &str)] = &[
    ("Gladiator", ""),
    ("Hunter", ""),
    ("Soldier", ""),
    ("Ornius Rider", ""),
    ("Diviner", ""),
];

const SPECIALTY: &[(&str, &str)] = &[
    ("Myrmidon", ""),
    ("Brigand", ""),
    ("Pugilist", ""),
    ("Archer", ""),
    ("Rogue", ""),
    ("Armored Knight", ""),
    ("Light Cavalry", ""),
    ("Charioteer", ""),
    ("Armored Ornius Rider", ""),
    ("Wing Soldier", ""),
    ("Priest", ""),
    ("Shaman", ""),
];

const ADVANCED: &[(&str, &str)] = &[
    ("Shido", ""),
    ("Dancer", "Leda: Great Dancer's Successor"),
    ("Warrior", ""),
    ("Blacksmith", "Dietrich: Enhance 10 Combat Arts"),
    ("Sniper", ""),
    ("Forest Knight", ""),
    ("Ranger", ""),
    ("Guardian", ""),
    ("Dreadnought", ""),
    ("Bardinger", ""),
    ("Cataphract", "Theodora: Send Supplies"),
    ("Elephant Rider", "Part III, unit Lv 35"),
    ("Caladrius", "Cai: Special Request from Pop"),
    ("Dragoon", ""),
    ("Ovate", ""),
    ("Bishop", ""),
    ("Troubadour", ""),
];

const MASTER: &[(&str, &str)] = &[
    ("Swordmaster", "Unlock after Mars' Temple Restoration"),
    ("High Savant", "Unlock after Smyrnos' Temple Restoration"),
    ("Battlemaster", ""),
    ("War Monk", ""),
    ("Bow Adept", ""),
    ("Bow Knight", ""),
    ("Shadow Seeker", ""),
    ("Sentinel", ""),
    ("Castle Knight", ""),
    ("Orichaldia", ""),
    ("Great Knight", ""),
    ("Celestial Trooper", ""),
    ("Bau Lord", ""),
    ("Druid", ""),
    ("Wiseman", ""),
    ("Valkyrium", ""),
];

const DIVINE: &[&str] = &[
    "The Blade",
    "The Apsara",
    "The Eternal",
    "The Godhand",
    "The Calamity",
    "The Trident",
    "The Cavalier",
    "The Avatar",
];

/// Every class in the guide, built once from the tier tables above so the
/// licence rules live in one place. `Elephant Rider` uses its own licence and
/// has no renown requirement in the captured facts.
pub fn classes() -> &'static [ClassRef] {
    static CLASSES: OnceLock<Vec<ClassRef>> = OnceLock::new();
    CLASSES.get_or_init(|| {
        let mut out = Vec::new();
        for (tier, list) in [
            ("Beginner", BEGINNER),
            ("Specialty", SPECIALTY),
            ("Advanced", ADVANCED),
            ("Master", MASTER),
        ] {
            let (license, ideal_level, renown_level) = match tier {
                "Beginner" => ("Beginner License", 5, 1),
                "Specialty" => ("Specialty License", 20, 4),
                "Advanced" => ("Advanced License", 35, 8),
                "Master" => ("Master License (Part III)", 45, 0),
                _ => ("", 0, 0),
            };
            for &(name, unlock) in list {
                let (license, ideal_level, renown_level) = if name == "Elephant Rider" {
                    ("Elephant License", 35, 0)
                } else {
                    (license, ideal_level, renown_level)
                };
                out.push(ClassRef {
                    name,
                    tier,
                    license,
                    ideal_level,
                    renown_level,
                    unlock,
                });
            }
        }
        for &name in DIVINE {
            out.push(ClassRef {
                name,
                tier: "Divine",
                license: "Divine License item",
                ideal_level: 0,
                renown_level: 0,
                unlock: "Temple of the Diadem items, Part III Section 4",
            });
        }
        out
    })
}

/// One playable character. `availability` lists the path and chapter where
/// the guide says the character joins; `likes` and `interests` are gift and
/// conversation preferences. Empty lists mean the guide data was not captured,
/// not that the character has none.
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
pub struct CharacterRef {
    pub name: &'static str,
    pub availability: &'static str,
    pub likes: &'static [&'static str],
    pub interests: &'static [&'static str],
}

const ALL_FOUR_EARLY: &str =
    "Riberia Wind Ch. 4; House Lamine Ch. 4; Megaira Ch. 5; Rose Tempest Ch. 4";
const ALL_FOUR_THREE: &str =
    "Riberia Wind Ch. 3; House Lamine Ch. 4; Megaira Ch. 5; Rose Tempest Ch. 4";

pub const CHARACTERS: &[CharacterRef] = &[
    CharacterRef {
        name: "Eshmel",
        availability: "The Savior Ch. 1",
        likes: &[
            "Ambitious people",
            "People of great talent",
            "Small and unnamed flowers",
        ],
        interests: &["Playing board games"],
    },
    CharacterRef {
        name: "Hong Hua",
        availability: "The Savior Ch. 1",
        likes: &["Memories of happier times"],
        interests: &[],
    },
    CharacterRef {
        name: "Troy",
        availability: "The Savior Ch. 2",
        likes: &["Her kin", "Natural scenes"],
        interests: &["Maintaining her weapons"],
    },
    CharacterRef {
        name: "Cai",
        availability: "Riberia Wind Ch. 1",
        likes: &["Physical training", "Catching animals"],
        interests: &["Fishing", "Spear training"],
    },
    CharacterRef {
        name: "Dietrich",
        availability: "House Lamine Ch. 1",
        likes: &["Objects of beauty", "Sweet things", "His little sister"],
        interests: &["Fighting the strong", "Meditating"],
    },
    CharacterRef {
        name: "Theodora",
        availability: "Megaira Ch. 1",
        likes: &["Fighting", "Seeing the people of Saramis thrive"],
        interests: &["Hunting", "Combat training"],
    },
    CharacterRef {
        name: "Leda",
        availability: "Rose Tempest Ch. 1",
        likes: &[
            "Memories of her parents",
            "Songs from home",
            "Gemstones",
            "Applause",
        ],
        interests: &["Tuning her vihuela", "Taking long horseback rides"],
    },
    CharacterRef {
        name: "Tialla",
        availability: "Riberia Wind Ch. 1; House Lamine Ch. 4; Megaira Ch. 5; Rose Tempest Ch. 4",
        likes: &[
            "Libraries",
            "Gossiping about love",
            "Alone time",
            "Her grandfather",
        ],
        interests: &["Reading", "Playing board games"],
    },
    CharacterRef {
        name: "Peter",
        availability: "Riberia Wind Ch. 1; House Lamine Ch. 4; Megaira Ch. 5; Rose Tempest Ch. 4",
        likes: &["His mother's home cooking", "Ginji fruits"],
        interests: &["Eating", "Watching clouds"],
    },
    CharacterRef {
        name: "Fabio",
        availability: "House Lamine Ch. 1; Rose Tempest Ch. 4",
        likes: &[
            "Suffering",
            "Half-forgotten feelings",
            "Dissecting beautiful things",
        ],
        interests: &["Drawing", "Conversing with thoughtful people"],
    },
    CharacterRef {
        name: "Mikaela",
        availability: "Riberia Wind Ch. 5; House Lamine Ch. 4; Megaira Ch. 5; Rose Tempest Ch. 4",
        likes: &["Moving her body", "Looking after others"],
        interests: &["Cooking", "Baking", "Brewing coffee"],
    },
    CharacterRef {
        name: "Bonaventure",
        availability: "Megaira Ch. 1",
        likes: &[
            "Knowledge",
            "Dialogue with sages",
            "Learning about other countries",
        ],
        interests: &["Cooking", "Reciting poetry"],
    },
    CharacterRef {
        name: "Tobias",
        availability: "Megaira Ch. 1",
        likes: &["Singing", "Interacting with others"],
        interests: &["Hunting", "Solitary camping"],
    },
    CharacterRef {
        name: "Lilian",
        availability: ALL_FOUR_EARLY,
        likes: &["Gold coins", "Gemstones", "Older men"],
        interests: &["Being frugal", "Hunting"],
    },
    CharacterRef {
        name: "Lysander",
        availability: ALL_FOUR_EARLY,
        likes: &["Skygazing", "Dining with women"],
        interests: &["Crafting throwing sticks", "Going on long rides"],
    },
    CharacterRef {
        name: "Buccar",
        availability: "House Lamine Ch. 4; Megaira Ch. 5; Rose Tempest Ch. 1",
        likes: &["Loyalty", "Training", "Dreaming about Leda's happiness"],
        interests: &["Cooking", "Mentoring young people"],
    },
    CharacterRef {
        name: "Sirocco",
        availability: "Riberia Wind Ch. 4; House Lamine Ch. 5; Megaira Ch. 5; Rose Tempest Ch. 1",
        likes: &["The goddess Kalla", "All women", "Reciting poetry"],
        interests: &["Reading", "Drawing portraits"],
    },
    CharacterRef {
        name: "Gaitz",
        availability: "House Lamine Ch. 4",
        likes: &["Tea from Sai", "Ferghanan horses", "Dueling", "Calligraphy"],
        interests: &["Brewing tea", "Practicing martial arts"],
    },
    CharacterRef {
        name: "Ursula",
        availability: "Riberia Wind Ch. 4; House Lamine Ch. 4; Megaira Ch. 5",
        likes: &[
            "Poetry",
            "Animals",
            "Flowers in the shade",
            "Counting money",
        ],
        interests: &["Reading", "Drawing pictures"],
    },
    CharacterRef {
        name: "Diego",
        availability: ALL_FOUR_THREE,
        likes: &[
            "Walking in the forest",
            "Foraging medicinal herbs",
            "Orchel",
        ],
        interests: &["Playing the flute", "Being devoted to Orchel"],
    },
    CharacterRef {
        name: "Ninae",
        availability: ALL_FOUR_THREE,
        likes: &[
            "Pitiable people",
            "Talking to spirits",
            "Her keepsake necklace",
            "Skygazing",
        ],
        interests: &["Daydreaming", "Training"],
    },
    CharacterRef {
        name: "Sha Lan",
        availability: "House Lamine Ch. 4; Rose Tempest Ch. 4",
        likes: &["Delicious food", "Drinks", "Socializing"],
        interests: &["Caring for Anatolia", "Studying"],
    },
    CharacterRef {
        name: "Guzran",
        availability: ALL_FOUR_THREE,
        likes: &["Booze", "Women", "Interesting people", "Young greenhorns"],
        interests: &["Boasting"],
    },
    CharacterRef {
        name: "Catania",
        availability: ALL_FOUR_THREE,
        likes: &["Sterling wares", "Sterling people", "Sterling meals"],
        interests: &["Gathering information", "Making a name for herself"],
    },
    CharacterRef {
        name: "Nydine",
        availability: ALL_FOUR_THREE,
        likes: &["Honoring her duties", "Caring for orniuses"],
        interests: &["Improving her combat abilities", "Reading"],
    },
    CharacterRef {
        name: "Benditz",
        availability: "Riberia Wind Ch. 6; House Lamine Ch. 5; Megaira Ch. 6; Rose Tempest Ch. 5",
        likes: &["The Great August's tactics", "Up-and-coming young people"],
        interests: &["Lecturing young people", "Reading"],
    },
    CharacterRef {
        name: "Noctula",
        availability: ALL_FOUR_THREE,
        likes: &["The city and its people", "Brawling"],
        interests: &["Sightseeing in the city", "Training"],
    },
    CharacterRef {
        name: "Peppe",
        availability: "Riberia Wind Ch. 3; House Lamine Ch. 4; Megaira Ch. 5",
        likes: &["The spirits", "The sun", "His hometown"],
        interests: &["Hunting", "People watching in the city"],
    },
    CharacterRef {
        name: "Seteth",
        availability: "Riberia Wind Ch. 3; Megaira Ch. 5; Rose Tempest Ch. 4",
        likes: &[
            "The teachings of Seiros",
            "Fishing",
            "His daughter",
            "Hardworking people",
        ],
        interests: &["Writing fables", "Preaching", "Teaching"],
    },
    CharacterRef {
        name: "Loretta",
        availability: ALL_FOUR_THREE,
        likes: &["Reliable people", "Sweets", "Her friends"],
        interests: &["Sword training", "Fishing"],
    },
    CharacterRef {
        name: "Goliath",
        availability: ALL_FOUR_EARLY,
        likes: &["Rampaging", "Food", "Animals", "Smoking meat"],
        interests: &["Training", "Competing as a gladiator"],
    },
    CharacterRef {
        name: "Fianna",
        availability: "Riberia Wind Ch. 4; House Lamine Ch. 4; Megaira Ch. 5; Rose Tempest Ch. 5",
        likes: &[
            "Books of poetry",
            "Spicy foods",
            "Coffee",
            "Trustworthy people",
        ],
        interests: &["Praying", "Going to the theater"],
    },
    CharacterRef {
        name: "Halvin",
        availability: "Riberia Wind Ch. 5; House Lamine Ch. 4; Megaira Ch. 5; Rose Tempest Ch. 4",
        likes: &[
            "Growing vegetables",
            "Shopping",
            "Street performing",
            "Cheering crowds",
        ],
        interests: &["Practicing magic tricks", "Housekeeping"],
    },
    CharacterRef {
        name: "Zarcone",
        availability: "Riberia Wind Ch. 5; House Lamine Ch. 4; Megaira Ch. 5; Rose Tempest Ch. 4",
        likes: &[
            "Money",
            "Violence",
            "Good women",
            "Vegetables",
            "Drinking with friends",
        ],
        interests: &["Tormenting the weak", "Pillaging"],
    },
    CharacterRef {
        name: "Majide",
        availability: "Riberia Wind Ch. 5; House Lamine Ch. 4; Megaira Ch. 5; Rose Tempest Ch. 4",
        likes: &["Booze", "Women", "Fighting", "Being strong"],
        interests: &["Fighting with annoying people"],
    },
    CharacterRef {
        name: "Kiroc",
        availability: "Riberia Wind Ch. 6; House Lamine Ch. 6; Megaira Ch. 7; Rose Tempest Ch. 5",
        likes: &["Thievery", "The open sea", "Ships", "Obedient underlings"],
        interests: &["Riding on ships", "Pirating"],
    },
    CharacterRef {
        name: "Nuzzuo",
        availability: "Riberia Wind Ch. 6; House Lamine Ch. 8; Megaira Ch. 9; Rose Tempest Ch. 8",
        likes: &["Tradition", "Honor", "Great power"],
        interests: &["Conversing with forest spirits"],
    },
    CharacterRef {
        name: "Creek",
        availability: "Part II",
        likes: &[],
        interests: &[],
    },
    CharacterRef {
        name: "Nathan",
        availability: "Part II",
        likes: &[],
        interests: &[],
    },
    CharacterRef {
        name: "Bertrand",
        availability: "Part III",
        likes: &[],
        interests: &[],
    },
    CharacterRef {
        name: "Talimun",
        availability: "Part III",
        likes: &[],
        interests: &[],
    },
    CharacterRef {
        name: "Anatolia",
        availability: "Part III",
        likes: &[],
        interests: &[],
    },
    CharacterRef {
        name: "Orchel",
        availability: "Part III",
        likes: &[],
        interests: &[],
    },
    CharacterRef {
        name: "Centurio",
        availability: "Part III",
        likes: &[],
        interests: &[],
    },
    CharacterRef {
        name: "Aswan",
        availability: "Part III",
        likes: &[],
        interests: &[],
    },
    CharacterRef {
        name: "Aurora",
        availability: "DLC wave 2 (Part III)",
        likes: &[],
        interests: &[],
    },
    CharacterRef {
        name: "Smyrnos",
        availability: "DLC wave 2 (Part III)",
        likes: &[],
        interests: &[],
    },
    CharacterRef {
        name: "Jurah",
        availability: "DLC wave 2 (Part III)",
        likes: &[],
        interests: &[],
    },
];

/// The class reference for an English class name, ignoring case and extra
/// spaces. `H_` prefixes and trailing dismounted tags are ignored by the
/// caller before this lookup.
pub fn class_info(name: &str) -> Option<ClassRef> {
    let wanted = name.trim().to_ascii_lowercase();
    classes()
        .iter()
        .copied()
        .find(|c| c.name.to_ascii_lowercase() == wanted)
}

/// The character reference for an English character name, ignoring case.
pub fn character_info(name: &str) -> Option<CharacterRef> {
    let wanted = name.trim().to_ascii_lowercase();
    CHARACTERS
        .iter()
        .copied()
        .find(|c| c.name.to_ascii_lowercase() == wanted)
}

/// The route reference for a save's route code.
pub fn route_info(code: u8) -> Option<RouteRef> {
    ROUTES.iter().copied().find(|r| r.code == Some(code))
}

/// A reference entry in a free-text search over class, character and route
/// names. The UI uses this for its reference browser.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SearchHit {
    Class(ClassRef),
    Character(CharacterRef),
    Route(RouteRef),
}

/// Search classes, characters and routes by name. An empty query returns
/// every entry, classes first, then characters, then routes.
pub fn search(query: &str) -> Vec<SearchHit> {
    let q = query.trim().to_ascii_lowercase();
    let hit = |s: &str| q.is_empty() || s.to_ascii_lowercase().contains(&q);
    let mut out = Vec::new();
    for c in classes() {
        if hit(c.name) {
            out.push(SearchHit::Class(*c));
        }
    }
    for c in CHARACTERS {
        if hit(c.name) || hit(c.availability) {
            out.push(SearchHit::Character(*c));
        }
    }
    for r in ROUTES {
        if hit(r.name) || r.lord.is_some_and(hit) {
            out.push(SearchHit::Route(*r));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn class_table_has_all_five_tiers_and_unique_names() {
        let list = classes();
        assert_eq!(list.len(), 58);
        let count = |tier: &str| list.iter().filter(|c| c.tier == tier).count();
        assert_eq!(count("Beginner"), 5);
        assert_eq!(count("Specialty"), 12);
        assert_eq!(count("Advanced"), 17);
        assert_eq!(count("Master"), 16);
        assert_eq!(count("Divine"), 8);
        let mut names: Vec<&str> = list.iter().map(|c| c.name).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), 58, "class names must be unique");
        for c in list {
            assert!(!c.name.is_empty());
            assert!(TIERS.contains(&c.tier));
        }
        let dancer = class_info("dancer").unwrap();
        assert_eq!(dancer.tier, "Advanced");
        assert_eq!(dancer.ideal_level, 35);
        assert!(dancer.unlock.contains("Leda"));
        assert_eq!(class_info("  DIVINE "), None);
        assert_eq!(class_info("The Blade").unwrap().tier, "Divine");
        let elephant = class_info("Elephant Rider").unwrap();
        assert_eq!(elephant.tier, "Advanced");
        assert_eq!(elephant.license, "Elephant License");
        assert_eq!(elephant.ideal_level, 35);
        assert_eq!(
            elephant.renown_level, 0,
            "Elephant Rider has no renown requirement"
        );
    }

    #[test]
    fn character_table_is_unique_and_every_entry_has_availability() {
        let mut names: Vec<&str> = CHARACTERS.iter().map(|c| c.name).collect();
        let total = names.len();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), total, "character names must be unique");
        assert_eq!(total, 48, "the captured guide rows must all be present");
        for c in CHARACTERS {
            assert!(!c.availability.is_empty(), "{} has no availability", c.name);
            // Empty preference lists are allowed only where the guide data
            // was not captured (Part II, Part III and DLC rows).
            if c.likes.is_empty() {
                assert!(
                    c.availability.starts_with("Part ") || c.availability.starts_with("DLC"),
                    "{} is missing captured prefs",
                    c.name
                );
            }
            assert!(c.likes.len() <= 5 && c.interests.len() <= 3);
        }
        let theodora = character_info("Theodora").unwrap();
        assert_eq!(theodora.availability, "Megaira Ch. 1");
        assert!(theodora.interests.contains(&"Hunting"));
        assert!(character_info("THEODORA").is_some());
        assert!(character_info("Nobody").is_none());
    }

    #[test]
    fn routes_match_the_save_codes_and_search_finds_all_three_kinds() {
        assert_eq!(route_info(1).unwrap().name, "Riberia Wind");
        assert_eq!(route_info(2).unwrap().lord, Some("Dietrich"));
        assert_eq!(route_info(3).unwrap().name, "Megaira");
        assert_eq!(route_info(4).unwrap().lord, Some("Leda"));
        assert_eq!(route_info(9).unwrap().lord, Some("Eshmel"));
        assert!(route_info(7).is_none());
        assert_eq!(search("").len(), 58 + CHARACTERS.len() + ROUTES.len());
        assert_eq!(CHARACTERS.len(), 48);
        let hits = search("theodora");
        assert!(hits
            .iter()
            .any(|h| matches!(h, SearchHit::Character(c) if c.name == "Theodora")));
        assert!(hits
            .iter()
            .any(|h| matches!(h, SearchHit::Route(r) if r.name == "Megaira")));
        let hits = search("dancer");
        assert!(hits
            .iter()
            .any(|h| matches!(h, SearchHit::Class(c) if c.name == "Dancer")));
        assert!(SOURCES
            .iter()
            .any(|s| s.id == "game8" && s.url.contains("game8.co")));
        assert!(SOURCES
            .iter()
            .any(|s| s.id == "fefw" && s.url.contains("github.com/vexcited/fefw")));
    }
}
