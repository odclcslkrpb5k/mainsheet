//! Which rules an element fulfils: by hand, and against the usual way, which goes from the element up.

#![expect(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::string_slice,
    clippy::arithmetic_side_effects,
    reason = "tests: a failure is a panic, and the numbers are the tests' own"
)]

use mainsheet_css::{Element, Error, Meter, Place, Pseudo, Rules, Sheet, Walk};

/// An element of a small tree: its name, what is said of it, its parent and its children.
#[derive(Debug, Clone, Default)]
struct Node {
    tag: String,
    said: Vec<(String, String)>,
    parent: Option<usize>,
    children: Vec<usize>,
    text: bool,
}

/// A page of 6 by 9 inches without its margins, in CSS pixels.
const PAGE: (f64, f64) = (432.0, 720.0);

struct At<'t>(&'t [Node], usize);

impl Element for At<'_> {
    fn tag(&self) -> &str {
        &self.0[self.1].tag
    }
    fn attribute(&self, name: &str) -> Option<&str> {
        self.0[self.1].said.iter().find(|said| said.0 == name).map(|said| said.1.as_str())
    }
    fn place(&self) -> Place {
        let Some(parent) = self.0[self.1].parent else {
            return Place { at: 1, of: 1, at_of_name: 1, of_name: 1 };
        };
        let all = &self.0[parent].children;
        let same: Vec<_> = all.iter().copied().filter(|c| self.0[*c].tag == self.tag()).collect();
        let place = |of: usize| u32::try_from(of).unwrap();
        let at = |list: &[usize]| place(list.iter().position(|c| *c == self.1).unwrap() + 1);
        Place {
            at: at(all),
            of: place(all.len()),
            at_of_name: at(&same),
            of_name: place(same.len()),
        }
    }
    fn is_empty(&self) -> bool {
        self.0[self.1].children.is_empty() && !self.0[self.1].text
    }
    fn language(&self) -> &str {
        let up = std::iter::successors(Some(self.1), |at| self.0[*at].parent);
        up.into_iter().find_map(|at| At(self.0, at).own_language()).unwrap_or_default()
    }
}

impl<'t> At<'t> {
    fn own_language(&self) -> Option<&'t str> {
        self.0[self.1].said.iter().find(|said| said.0 == "lang").map(|said| said.1.as_str())
    }
}

/// A tree written as `name.class#id[a=b](children)`; `'` is some text.
fn tree(text: &str) -> Vec<Node> {
    let mut nodes: Vec<Node> = vec![];
    let mut open: Vec<usize> = vec![];
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        rest = &rest[1..];
        match c {
            '(' => open.push(nodes.len() - 1),
            ')' => drop(open.pop()),
            '\'' => nodes[*open.last().unwrap()].text = true,
            ' ' => {}
            first => {
                let end = rest.find(['(', ')', ' ']).unwrap_or(rest.len());
                let word = format!("{first}{}", &rest[..end]);
                rest = &rest[end..];
                let mut node = Node { parent: open.last().copied(), ..Node::default() };
                let (head, said) = word.split_once('[').unwrap_or((&word, ""));
                for pair in said.trim_end_matches(']').split("][").filter_map(|s| s.split_once('='))
                {
                    node.said.push((pair.0.into(), pair.1.replace('_', " ")));
                }
                let (head, id) = head.split_once('#').unwrap_or((head, ""));
                let mut names = head.split('.');
                node.tag = names.next().unwrap().into();
                let classes: Vec<_> = names.collect();
                node.said.push(("class".into(), classes.join(" ")));
                if !id.is_empty() {
                    node.said.push(("id".into(), id.into()));
                }
                let at = nodes.len();
                if let Some(parent) = node.parent {
                    nodes[parent].children.push(at);
                }
                nodes.push(node);
            }
        }
    }
    nodes
}

/// Which elements, by number, fulfil which rules; each with the weight and what it is for.
fn walk(nodes: &[Node], sheet: &str) -> Vec<Vec<(u32, u32, Option<Pseudo>)>> {
    let mut rules = Rules::default();
    rules.add(Sheet::read(sheet, PAGE, &mut Meter::new(1 << 30)).unwrap(), 0).unwrap();
    let mut walk = Walk::new(&rules).unwrap();
    let mut meter = Meter::new(1 << 40);
    let mut all = vec![];
    for (at, node) in nodes.iter().enumerate() {
        // Those that are open and do not hold it are left first.
        if at > 0 {
            let depth = |mut at: usize| {
                let mut depth = 0;
                while let Some(parent) = nodes[at].parent {
                    (at, depth) = (parent, depth + 1);
                }
                depth
            };
            (0..depth(at - 1) - depth(node.parent.unwrap())).for_each(|_| walk.leave());
        }
        let mut found: Vec<_> = walk
            .enter(&At(nodes, at), &mut meter)
            .unwrap()
            .iter()
            .map(|f| (f.block, f.weight, f.pseudo))
            .collect();
        found.sort_unstable();
        all.push(found);
    }
    all
}

/// The numbers of the elements that a selector is for.
fn fulfil(nodes: &[Node], selector: &str) -> Vec<usize> {
    let all = walk(nodes, &format!("{selector}{{a:1}}"));
    all.iter().enumerate().filter(|(_, found)| !found.is_empty()).map(|(at, _)| at).collect()
}

#[test]
fn selectors_are_for_the_elements_they_say() {
    // 0 html, 1 body, 2 h1, 3 p.a, 4 em, 5 p.a.b#x, 6 a, 7 div, 8 p, 9 span, 10 p.b, 11 hr
    let nodes = tree(
        "html(body[lang=en-GB](h1(') p.a[title=one_two](em) p.a.b#x(a[href=y](')) div[epub:type=note](p(span(')) p.b[lang=fr] hr)))",
    );
    let of = |selector: &str| fulfil(&nodes, selector);
    for (selector, wanted) in [
        ("*", (0..12).collect::<Vec<_>>()),
        ("p", vec![3, 5, 8, 10]),
        (".a", vec![3, 5]),
        ("p.a.b", vec![5]),
        ("#x", vec![5]),
        ("em, hr", vec![4, 11]),
        ("div p", vec![8, 10]),
        ("body > p", vec![3, 5]),
        ("html p span", vec![9]),
        ("h1 + p", vec![3]),
        ("h1 ~ p", vec![3, 5]),
        ("h1+p+p > a", vec![6]),
        ("body p + p", vec![5, 10]),
        ("p ~ div > p.b", vec![10]),
        ("[title]", vec![3]),
        ("[title=\"one two\"]", vec![3]),
        ("p[title~=two]", vec![3]),
        ("[title^='one']", vec![3]),
        ("[title$=o]", vec![3]),
        ("[title*='e t']", vec![3]),
        ("[title^='']", vec![]),
        ("[lang|=en]", vec![1]),
        ("[lang|='en-G']", vec![]),
        (":lang(EN)", (1..10).chain([11]).collect()),
        ("p:lang(fr)", vec![10]),
        (":root", vec![0]),
        (":link", vec![6]),
        ("a:hover", vec![]),
        ("a:not(:hover)", vec![6]),
        ("p:not(.a)", vec![8, 10]),
        ("p:not(*)", vec![]),
        ("body > :first-child", vec![2]),
        ("div > :last-child", vec![11]),
        ("p:first-child", vec![8]),
        ("p:first-of-type", vec![3, 8]),
        ("p:last-of-type", vec![5, 10]),
        ("body > :nth-child(2n+1)", vec![2, 5]),
        ("body > :nth-child(even)", vec![3, 7]),
        ("body > :nth-child(-n+2)", vec![2, 3]),
        ("body > :nth-child(3)", vec![5]),
        ("body > :nth-last-child( odd )", vec![3, 7]),
        ("p:nth-of-type( 2n )", vec![5, 10]),
        ("body > :nth-child(n + 3)", vec![5, 7]),
        ("div > :empty", vec![10, 11]),
        // Not known, wrong, or one of a list that is: no rule.
        ("p:has(em)", vec![]),
        ("p, :none", vec![]),
        ("> p", vec![]),
        ("p >", vec![]),
        ("p..a", vec![]),
        ("p:nth-child(x)", vec![]),
        ("p:not(p a)", vec![]),
        ("[a|b]", vec![]),
        (".a p.b em", vec![]),
        ("P", vec![]),
    ] {
        assert_eq!(of(selector), wanted, "{selector}");
    }
}

#[test]
fn names_of_other_languages_must_be_said() {
    let nodes = tree("html(div[epub:type=note](p[xml:lang=fr]) p[type=note])");
    let of = |rest: &str| {
        let sheet = "@namespace e 'http://www.idpf.org/2007/ops'; @namespace h url(http://www.w3.org/1999/xhtml);
            @namespace x url(\"http://www.w3.org/XML/1998/namespace\"); @namespace s 'svg';";
        let all = walk(&nodes, &format!("{sheet} {rest}{{a:1}}"));
        all.iter()
            .enumerate()
            .filter(|(_, found)| !found.is_empty())
            .map(|(at, _)| at)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        (of("[e|type~=note]"), of("div[e|type]"), of("[type=note]")),
        (vec![1], vec![1], vec![3])
    );
    assert_eq!((of("[x|lang|=fr]"), of("h|p"), of("h|*")), (vec![2], vec![2, 3], vec![0, 1, 2, 3]));
    // An attribute of that very name, and one of HTML's, are other ones; what is never there is not there.
    assert_eq!(
        (of("[e\\:type]"), of("[h|type]"), of("s|p"), of("[s|type]")),
        (vec![], vec![], vec![], vec![])
    );
    assert_eq!(of("div:not([e\\:type])"), [1]);
    // `*|` is any language, and a bare `|` none.
    assert_eq!((of("*|p"), of("*|*[type]"), of("|p")), (vec![2, 3], vec![3], vec![]));
    // A word that nobody said makes the rule wrong.
    assert_eq!((of("p, [f|type]"), of("p, f|p"), of("p, h|")), (vec![], vec![], vec![]));
}

/// Whether each rule holds for an element is what Chrome says of it.
#[test]
fn sheets_are_read_as_browsers_read_them() {
    let nodes = tree("html(div.y(p.x#i[type=A]))");
    let of = |sheet: &str| !walk(&nodes, sheet)[2].is_empty();
    for sheet in [
        "p/* a */.x{a:1}",
        "div/**/ /**/p{a:1}",
        "p:only-child{a:1}",
        "p:only-of-type{a:1}",
        "p:not(.y, .z){a:1}",
        "p:not(.y.x){a:1}",
        ":is(q, p.x){a:1}",
        ":where(.x){a:1}",
        ":not(:not(p)){a:1}",
        "[type=a i]{a:1}",
        "[type='A' s]{a:1}",
        "p:nth-child(2n/**/ + 1){a:1}",
        "p:nth-child( +1 ){a:1}",
        "p:nth-child(-0n+1){a:1}",
        "p:nth-child(99999999999999n + 1){a:1}",
        "@media /* a, b */ screen{p{a:1}}",
        "@media /* none */{p{a:1}}",
        "@media (monochrome:0){p{a:1}}",
        "@media (prefers-color-scheme: light){p{a:1}}",
        "@media print, screen{p{a:1}}",
        "@font-face{x:y}@namespace 'a';p{a:1}",
        "@namespace 'http://www.w3.org/1999/xhtml';p{a:1}",
        "<!-- p{a:1} -->",
        "@supports (display: flex) {p{a:1}}",
        "@supports not (x: y) {p{a:1}}",
        "@supports (x: y) or ((color: red) and (not (x: y))) {p{a:1}}",
        "p.x{[;b:2;];a:1}",
    ] {
        assert!(of(sheet), "{sheet}");
    }
    for sheet in [
        "div/**/p{a:1}",
        "*p.x{a:1}",
        ".x*{a:1}",
        "#1i{a:1}",
        "p:nth-child(2n 1){a:1}",
        "p:nth-child(1 n){a:1}",
        "p:nth-child(1.0){a:1}",
        "p:nth-child(+ 1){a:1}",
        "p:not(.y .x){a:1}",
        "p:not(){a:1}",
        "p:not(.x, .y){a:1}",
        ":only-child:not(p){a:1}",
        "[type=a]{a:1}",
        "[type=a j]{a:1}",
        "@media screen{<!-- p{a:1} }",
        "@media (prefers-color-scheme: dark){p{a:1}}",
        "@media (monochrome){p{a:1}}",
        "@supports (x: y) {p{a:1}}",
        "@supports (color: red) and (x: y) {p{a:1}}",
        "@supports not (color: red) {p{a:1}}",
        "@supports color: red {p{a:1}}",
        "@namespace 'http://www.w3.org/2000/svg';p{a:1}",
        "@namespace 'http://www.w3.org/2000/svg';.x{a:1}",
        "@namespace 'http://www.w3.org/2000/svg';*{a:1}",
    ] {
        assert!(!of(sheet), "{sheet}");
    }
    // `:is()` counts as the heaviest in it, `:where()` as nothing, and `:not()` as what is in it.
    let weight = |sheet: &str| walk(&nodes, sheet)[2][0].1;
    assert_eq!(weight(":is(p, #i){a:1}"), 1 << 20);
    assert_eq!(weight(":where(p, #i){a:1}"), 0);
    assert_eq!(weight("p:not(.y, #z){a:1}"), (1 << 20) + 1);
}

/// What is too long to be read is told: passed over, it could show what it hides.
#[test]
fn nothing_too_long_is_passed_over() {
    let read = |sheet: &str| Sheet::read(sheet, PAGE, &mut Meter::new(1 << 32)).map(drop);
    let limit = |sheet: &str| assert!(matches!(read(sheet), Err(Error::Limit(_))));
    limit(&format!("p{}{{a:1}}", ".x".repeat(40)));
    limit(&format!("{}p{{a:1}}", "p ".repeat(20)));
    limit(&format!("p{}{{a:1}}", ":not(".repeat(20)));
    limit(&format!("p:is({}p){{a:1}}", "p,".repeat(40)));
    // All selectors of a sheet are counted as they are read: half a million would take a gigabyte.
    limit(&format!("{}a{{x:y}}", "a,".repeat(1 << 19)));
    limit(&"a{x:y}".repeat(20_001));
    assert_eq!(read(&"a{x:y}".repeat(20_000)), Ok(()));
}

/// What a reviewer hung a helper with: each is paid for now, by what it takes.
#[test]
fn letters_that_are_compared_are_paid_for() {
    let cost = |nodes: &[Node], sheet: &str| {
        let mut meter = Meter::new(1 << 40);
        let mut rules = Rules::new(&mut meter).unwrap();
        rules.add(Sheet::read(sheet, PAGE, &mut meter).unwrap(), 0).unwrap();
        let before = meter.used();
        let mut walk = Walk::new(&rules).unwrap();
        for at in 0..nodes.len() {
            walk.enter(&At(nodes, at), &mut meter).unwrap();
        }
        meter.used() - before
    };
    // A class, a language, an attribute: what is wanted has 10,000 letters more, and so has what is there.
    let long = "a".repeat(10_000);
    for (said, sheet) in [
        ("lang", format!(":lang({long}){{a:1}}")),
        ("id", format!("#{long}{{a:1}}")),
        ("type", format!("[type={long}]{{a:1}}")),
        ("class", format!("[class~={long}]{{a:1}}")),
    ] {
        let node =
            |value: &str| Node { said: vec![(said.into(), value.into())], ..Node::default() };
        let (short, other) = (cost(&[node("a")], "#a{a:1}"), cost(&[node(&long)], &sheet));
        assert!(other >= short + 9_000, "{said}: {short} {other}");
    }
    // Two conditions, for an element with one class or with a thousand: the same once they are in order, which is paid once.
    let many = Node {
        said: vec![("class".into(), format!("x y {}", "z ".repeat(1000)))],
        ..Node::default()
    };
    let (one, two) =
        (cost(std::slice::from_ref(&many), ".x.y{a:1}"), cost(&[many], &".x.y{a:1}".repeat(101)));
    assert!(two - one < 20_000, "{one} {two}");
}

#[test]
fn rules_weigh_what_the_standard_says() {
    let nodes = tree("p.a#x(')");
    let found = walk(
        &nodes,
        "p{a:1} .a{a:1} #x{a:1} p.a[id]:not(#y){a:1} *{a:1} p::first-line{a:1} .a:before{a:1} .a.a{a:1}",
    );
    let of = |ids: u32, classes: u32, names: u32| (ids << 20) + (classes << 10) + names;
    assert_eq!(
        found[0],
        [
            (0, of(0, 0, 1), None),
            (1, of(0, 1, 0), None),
            (2, of(1, 0, 0), None),
            (3, of(1, 2, 1), None),
            (4, 0, None),
            (5, of(0, 0, 2), Some(Pseudo::FirstLine)),
            (6, of(0, 1, 1), Some(Pseudo::Before)),
            (7, of(0, 2, 0), None),
        ]
    );
    // One rule by two of its selectors is told twice, each with its weight.
    assert_eq!(walk(&nodes, "p, .a{a:1}")[0], [(0, of(0, 0, 1), None), (0, of(0, 1, 0), None)]);
}

/// Numbers by chance that are the same each time.
struct Chance(u64);

impl Chance {
    fn below(&mut self, n: usize) -> usize {
        // A multiplier and an addend of Knuth's MMIX.
        self.0 =
            self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        usize::try_from(self.0 >> 33).unwrap() % n
    }
}

/// Whether an element fulfils the parts of a selector up to `last`, by going back from it: each a joint and a condition.
fn by_going_back(nodes: &[Node], parts: &[(char, usize)], last: usize, at: usize) -> bool {
    let place = At(nodes, at).place();
    let has = |class: &str| nodes[at].said[0].1.split(' ').any(|c| c == class);
    let holds = match parts[last].1 {
        0 => true,
        1 => nodes[at].tag == "p",
        2 => nodes[at].tag == "q",
        3 => has("x"),
        4 => !has("x"),
        5 => place.at == 1,
        6 => place.at == place.of,
        7 => place.at_of_name % 2 == 1,
        _ => has("x") && has("y"),
    };
    let Some(before) = last.checked_sub(1).filter(|_| holds) else { return holds };
    let Some(parent) = nodes[at].parent else { return false };
    let back = |at: usize| by_going_back(nodes, parts, before, at);
    let elder: Vec<_> = nodes[parent].children.iter().copied().take_while(|c| *c != at).collect();
    match parts[last].0 {
        '>' => back(parent),
        '+' => elder.last().is_some_and(|c| back(*c)),
        '~' => elder.into_iter().any(back),
        _ => std::iter::successors(Some(parent), |at| nodes[*at].parent).any(back),
    }
}

#[test]
fn from_the_root_down_is_the_same_as_from_the_element_up() {
    const CONDITIONS: [&str; 9] = [
        "*",
        "p",
        "q",
        ".x",
        ":not(.x)",
        ":first-child",
        ":last-child",
        ":nth-of-type(2n+1)",
        ".x.y",
    ];
    let mut chance = Chance(1);
    let mut matches = 0;
    for _ in 0..300 {
        // Thirty elements, deep rather than wide.
        let mut nodes = vec![Node {
            tag: "p".into(),
            said: vec![("class".into(), "x".into())],
            ..Node::default()
        }];
        let mut path = vec![0];
        for at in 1..30 {
            path.truncate(1 + chance.below(path.len()).max(chance.below(path.len())));
            let parent = *path.last().unwrap();
            let class = ["", "x", "y", "x y", "x x"][chance.below(5)];
            nodes[parent].children.push(at);
            nodes.push(Node {
                tag: ["p", "q"][chance.below(2)].into(),
                said: vec![("class".into(), class.into())],
                parent: Some(parent),
                ..Node::default()
            });
            path.push(at);
        }
        let selectors: Vec<Vec<(char, usize)>> = (0..20)
            .map(|_| {
                (0..=chance.below(6))
                    .map(|_| ([' ', '>', '+', '~'][chance.below(4)], chance.below(9)))
                    .collect()
            })
            .collect();
        let sheet: Vec<_> = selectors
            .iter()
            .map(|parts| {
                let words = parts.iter().enumerate().map(|(i, (joint, c))| {
                    format!("{} {}", if i == 0 { ' ' } else { *joint }, CONDITIONS[*c])
                });
                words.collect::<Vec<_>>().concat() + "{a:1}"
            })
            .collect();
        let found = walk(&nodes, &sheet.concat());
        for (at, found) in found.iter().enumerate() {
            let wanted: Vec<u32> = (0..20)
                .filter(|s| {
                    by_going_back(
                        &nodes,
                        &selectors[usize::try_from(*s).unwrap()],
                        selectors[usize::try_from(*s).unwrap()].len() - 1,
                        at,
                    )
                })
                .collect();
            assert_eq!(
                found.iter().map(|f| f.0).collect::<Vec<_>>(),
                wanted,
                "{at} {nodes:?} {sheet:?}"
            );
            matches += wanted.len();
        }
    }
    assert!(matches > 20_000, "{matches}");
}

#[test]
fn no_selector_costs_more_than_its_parts() {
    // Two hundred elements in each other, and one selector that all of them begin to fulfil: from the element up it takes
    // 10^12 trials with eight parts (docs/plan-epub.md §6).
    let nodes = tree(&("p(".repeat(200) + "q" + &")".repeat(200)));
    let cost = |parts: usize| {
        let sheet = "p ".repeat(parts) + "z{a:1}";
        let mut rules = Rules::default();
        rules
            .add(Sheet::read(&sheet, (432.0, 720.0), &mut Meter::new(1 << 30)).unwrap(), 0)
            .unwrap();
        let mut walk = Walk::new(&rules).unwrap();
        let mut meter = Meter::new(1 << 40);
        for at in 0..nodes.len() {
            walk.enter(&At(&nodes, at), &mut meter).unwrap();
        }
        meter.used()
    };
    let (one, fifteen) = (cost(1), cost(15));
    assert!(fifteen < one * 4, "{one} {fifteen}");
}

#[test]
fn every_rule_that_is_tried_is_paid_for() {
    let nodes = tree("p");
    let cost = |rules_of_it: usize| {
        let mut rules = Rules::default();
        // None fulfils: they are only tried.
        let sheet = "a > p{a:1}".repeat(rules_of_it);
        rules
            .add(Sheet::read(&sheet, (432.0, 720.0), &mut Meter::new(1 << 30)).unwrap(), 0)
            .unwrap();
        let mut meter = Meter::new(1 << 40);
        Walk::new(&rules).unwrap().enter(&At(&nodes, 0), &mut meter).unwrap();
        meter.used()
    };
    assert!(cost(9_000) > cost(1) + 9_000 * 5, "{} {}", cost(1), cost(9_000));
}

#[test]
fn limits_hold() {
    let rules = Rules::default();
    let mut walk = Walk::new(&rules).unwrap();
    let mut meter = Meter::new(1 << 30);
    let nodes = tree("p");
    for _ in 0..256 {
        walk.enter(&At(&nodes, 0), &mut meter).unwrap();
    }
    let error = walk.enter(&At(&nodes, 0), &mut meter).unwrap_err();
    assert_eq!(error, Error::Limit("the depth of a chapter"));
    // More left than entered is nothing.
    (0..300).for_each(|_| walk.leave());
    assert_eq!(walk.enter(&At(&nodes, 0), &mut Meter::new(10)).unwrap_err(), Error::WorkLimit);
}
