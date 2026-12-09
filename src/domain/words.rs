// SPDX-License-Identifier: MIT
//! Word lists for readable short-link slugs (`calm-otter`). Written for OGARI.

pub const ADJECTIVES: &[&str] = &[
    "able", "airy", "amber", "ample", "azure", "balmy", "bold", "brave", "breezy", "bright",
    "brisk", "bubbly", "calm", "candid", "cheery", "chill", "civic", "clean", "clear", "clever",
    "cloudy", "cosmic", "cozy", "crisp", "curly", "dainty", "dapper", "daring", "dewy", "dizzy",
    "dreamy", "dusky", "eager", "early", "easy", "elated", "epic", "fair", "fancy", "fast",
    "feisty", "fiery", "fluffy", "fond", "frosty", "funky", "fuzzy", "gentle", "giddy", "glad",
    "gleaming", "golden", "grand", "grassy", "happy", "hardy", "hazy", "hearty", "honest",
    "humble", "icy", "ideal", "jade", "jolly", "jovial", "keen", "kind", "lavish", "leafy",
    "level", "lively", "lofty", "loyal", "lucid", "lucky", "lunar", "magic", "mellow", "merry",
    "mighty", "minty", "misty", "modest", "mossy", "neat", "nimble", "noble", "nutty", "oaken",
    "olive", "orange", "peachy", "pearly", "perky", "plucky", "plush", "polite", "proud", "quick",
    "quiet", "rapid", "rosy", "royal", "rustic", "sandy", "savvy", "serene", "shiny", "silky",
    "silver", "sleepy", "smooth", "snappy", "snowy", "solar", "spicy", "spry", "starry", "steady",
    "sunny", "sweet", "swift", "tidy", "tranquil", "trusty", "upbeat", "velvet", "vivid", "warm",
    "witty", "zesty", "zippy",
];

pub const NOUNS: &[&str] = &[
    "acorn", "anchor", "apple", "aspen", "badger", "bagel", "bamboo", "beacon", "beetle", "birch",
    "bison", "blossom", "breeze", "brook", "buffalo", "button", "cactus", "camel", "canyon",
    "cedar", "cherry", "cloud", "clover", "comet", "coral", "cricket", "crow", "daisy", "delta",
    "dingo", "dolphin", "dune", "eagle", "ember", "falcon", "fern", "ferret", "fig", "finch",
    "fjord", "flame", "forest", "fox", "gazelle", "gecko", "glacier", "grove", "harbor", "hawk",
    "hazel", "hedgehog", "heron", "hill", "island", "ivy", "jaguar", "jasmine", "kayak", "kestrel",
    "kiwi", "koala", "lagoon", "lantern", "lark", "lemon", "lily", "lotus", "lynx", "maple",
    "meadow", "meteor", "mango", "marmot", "moose", "moth", "nebula", "nutmeg", "oasis", "ocean",
    "orchid", "osprey", "otter", "owl", "panda", "pebble", "pepper", "pine", "planet", "plum",
    "pony", "poppy", "prairie", "puffin", "quail", "quartz", "rabbit", "raven", "reef", "river",
    "robin", "rocket", "saffron", "salmon", "sparrow", "spruce", "squid", "star", "stone",
    "summit", "swan", "thistle", "tiger", "tulip", "tundra", "turtle", "valley", "violet",
    "walnut", "walrus", "willow", "wombat", "wren", "yak", "zebra",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_are_slug_safe_and_unique() {
        for list in [ADJECTIVES, NOUNS] {
            let mut sorted: Vec<_> = list.to_vec();
            sorted.sort_unstable();
            sorted.dedup();
            assert_eq!(sorted.len(), list.len(), "duplicate word");
            assert!(
                list.iter()
                    .all(|w| w.chars().all(|c| c.is_ascii_lowercase()))
            );
        }
    }
}
