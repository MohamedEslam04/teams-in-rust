//! The cities Settings offers for the prayer times: the capital of each Egyptian governorate and
//! a few well-known ones. The English name is what is saved; the picker shows the one in the
//! language of the app.

pub struct City {
    pub name: &'static str,
    pub name_ar: &'static str,
    pub lat: f64,
    pub lng: f64,
}

/// What a new setting and an unknown saved name use.
pub const DEFAULT: &str = "Cairo";

macro_rules! city {
    ($en:expr, $ar:expr, $lat:expr, $lng:expr) => {
        City {
            name: $en,
            name_ar: $ar,
            lat: $lat,
            lng: $lng,
        }
    };
}

pub const CITIES: &[City] = &[
    city!("Cairo", "القاهرة", 30.0444, 31.2357),
    city!("Giza", "الجيزة", 30.0131, 31.2089),
    city!("Alexandria", "الإسكندرية", 31.2001, 29.9187),
    city!("Banha", "بنها", 30.4659, 31.1848),
    city!("Shebin El Kom", "شبين الكوم", 30.5594, 31.0119),
    city!("Tanta", "طنطا", 30.7865, 31.0004),
    city!("Damanhur", "دمنهور", 31.0341, 30.4682),
    city!("Kafr El Sheikh", "كفر الشيخ", 31.1107, 30.9388),
    city!("Mansoura", "المنصورة", 31.0409, 31.3785),
    city!("Zagazig", "الزقازيق", 30.5877, 31.5020),
    city!("Damietta", "دمياط", 31.4165, 31.8133),
    city!("Port Said", "بورسعيد", 31.2653, 32.3019),
    city!("Ismailia", "الإسماعيلية", 30.5965, 32.2715),
    city!("Suez", "السويس", 29.9668, 32.5498),
    city!("El Arish", "العريش", 31.1316, 33.7984),
    city!("El Tor", "الطور", 28.2411, 33.6221),
    city!("Sharm El Sheikh", "شرم الشيخ", 27.9158, 34.3300),
    city!("Fayoum", "الفيوم", 29.3084, 30.8428),
    city!("Beni Suef", "بني سويف", 29.0661, 31.0994),
    city!("Minya", "المنيا", 28.1099, 30.7503),
    city!("Asyut", "أسيوط", 27.1783, 31.1859),
    city!("Sohag", "سوهاج", 26.5591, 31.6948),
    city!("Qena", "قنا", 26.1551, 32.7160),
    city!("Luxor", "الأقصر", 25.6872, 32.6396),
    city!("Aswan", "أسوان", 24.0889, 32.8998),
    city!("Hurghada", "الغردقة", 27.2579, 33.8116),
    city!("Kharga", "الخارجة", 25.4390, 30.5586),
    city!("Marsa Matruh", "مرسى مطروح", 31.3543, 27.2373),
];

/// The city saved under `name` (the English name), Cairo for a name that is not in the list.
pub fn by_name(name: &str) -> &'static City {
    CITIES
        .iter()
        .find(|c| c.name == name)
        .or_else(|| CITIES.iter().find(|c| c.name == DEFAULT))
        .unwrap_or(&CITIES[0])
}

/// The city whose name in either language is `shown` (what the picker handed back).
pub fn by_shown(shown: &str) -> Option<&'static City> {
    CITIES
        .iter()
        .find(|c| c.name == shown || c.name_ar == shown)
}

/// The city's name as the picker shows it.
pub fn shown(city: &City, arabic: bool) -> &'static str {
    if arabic { city.name_ar } else { city.name }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unknown_name_is_cairo() {
        assert_eq!(by_name("Atlantis").name, "Cairo");
        assert_eq!(by_name("").name, "Cairo");
        assert_eq!(by_name("Luxor").name, "Luxor");
    }

    #[test]
    fn the_picker_answer_finds_the_city_in_either_language() {
        assert_eq!(by_shown("Aswan").map(|c| c.name), Some("Aswan"));
        assert_eq!(by_shown("أسوان").map(|c| c.name), Some("Aswan"));
        assert!(by_shown("Atlantis").is_none());
    }

    #[test]
    fn every_city_is_in_egypt_and_named_once() {
        for c in CITIES {
            assert!((22.0..=32.0).contains(&c.lat), "{}", c.name);
            assert!((24.0..=36.5).contains(&c.lng), "{}", c.name);
            assert_eq!(CITIES.iter().filter(|o| o.name == c.name).count(), 1);
            assert_eq!(CITIES.iter().filter(|o| o.name_ar == c.name_ar).count(), 1);
        }
        assert!(CITIES.iter().any(|c| c.name == DEFAULT));
    }
}
