//! Lenient numbers for arguments a model writes.
//!
//! Tool schemas ask for JSON numbers, but some gateway models send `"15"` or
//! `"4"`. Rejecting the whole call over that spelling loses a valid request and
//! costs extra model turns, so every model-facing numeric field decodes both
//! forms. The schema still asks for a number; only decoding is lenient.
//!
//! Use these through `#[serde(deserialize_with = "...")]` on the argument
//! structs in `tools`, `dance`, `vocab` and `reminder`.

/// Generate a required and an optional decoder for one integer type.
///
/// Floats are accepted when they are whole. The optional decoder also maps
/// `null` to `None`.
macro_rules! lenient_int {
    ($required:ident, $optional:ident, $ty:ty) => {
        /// Decode the integer from a JSON number or a numeric string.
        pub fn $required<'de, D>(deserializer: D) -> Result<$ty, D::Error>
        where
            D: serde::Deserializer<'de>,
        {
            struct NumberVisitor;

            impl<'de> serde::de::Visitor<'de> for NumberVisitor {
                type Value = $ty;

                fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                    formatter.write_str("a whole number or a numeric string")
                }

                fn visit_u64<E: serde::de::Error>(self, value: u64) -> Result<Self::Value, E> {
                    <$ty>::try_from(value).map_err(|_| E::custom("the number is too large"))
                }

                fn visit_i64<E: serde::de::Error>(self, value: i64) -> Result<Self::Value, E> {
                    <$ty>::try_from(value).map_err(|_| E::custom("the number is out of range"))
                }

                fn visit_f64<E: serde::de::Error>(self, value: f64) -> Result<Self::Value, E> {
                    if value.fract() != 0.0 {
                        return Err(E::custom("the number must be whole"));
                    }
                    <$ty>::try_from(value as i64)
                        .map_err(|_| E::custom("the number is out of range"))
                }

                fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<Self::Value, E> {
                    value
                        .trim()
                        .parse::<$ty>()
                        .map_err(|_| E::custom("the string must be a whole number"))
                }
            }

            deserializer.deserialize_any(NumberVisitor)
        }

        /// Decode `Option` of the integer; `null` is `None`.
        pub fn $optional<'de, D>(deserializer: D) -> Result<Option<$ty>, D::Error>
        where
            D: serde::Deserializer<'de>,
        {
            struct OptionalVisitor;

            impl<'de> serde::de::Visitor<'de> for OptionalVisitor {
                type Value = Option<$ty>;

                fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                    formatter.write_str("a whole number, a numeric string or null")
                }

                fn visit_unit<E>(self) -> Result<Self::Value, E> {
                    Ok(None)
                }

                fn visit_none<E>(self) -> Result<Self::Value, E> {
                    Ok(None)
                }

                fn visit_some<D>(self, deserializer: D) -> Result<Self::Value, D::Error>
                where
                    D: serde::Deserializer<'de>,
                {
                    $required(deserializer).map(Some)
                }
            }

            deserializer.deserialize_option(OptionalVisitor)
        }
    };
}

lenient_int!(u8_or_string, optional_u8, u8);
lenient_int!(u32_or_string, optional_u32, u32);
lenient_int!(usize_or_string, optional_usize, usize);
lenient_int!(isize_or_string, optional_isize, isize);

/// Decode seconds from a JSON number or a numeric string.
pub fn f64_or_string<'de, D>(deserializer: D) -> Result<f64, D::Error>
where
    D: serde::Deserializer<'de>,
{
    struct SecondsVisitor;

    impl<'de> serde::de::Visitor<'de> for SecondsVisitor {
        type Value = f64;

        fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str("a number of seconds or a numeric string")
        }

        fn visit_f64<E: serde::de::Error>(self, value: f64) -> Result<Self::Value, E> {
            if value.is_finite() {
                Ok(value)
            } else {
                Err(E::custom("the number must be finite"))
            }
        }

        fn visit_u64<E: serde::de::Error>(self, value: u64) -> Result<Self::Value, E> {
            Ok(value as f64)
        }

        fn visit_i64<E: serde::de::Error>(self, value: i64) -> Result<Self::Value, E> {
            Ok(value as f64)
        }

        fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<Self::Value, E> {
            value
                .trim()
                .parse::<f64>()
                .ok()
                .filter(|parsed| parsed.is_finite())
                .ok_or_else(|| E::custom("the string must be a number"))
        }
    }

    deserializer.deserialize_any(SecondsVisitor)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[derive(Debug, PartialEq, serde::Deserialize, schemars::JsonSchema)]
    struct Sample {
        #[serde(default, deserialize_with = "optional_u8")]
        importance: Option<u8>,
        #[serde(default, deserialize_with = "optional_u32")]
        count: Option<u32>,
        #[serde(default, deserialize_with = "f64_or_string")]
        hold: f64,
        #[serde(deserialize_with = "u32_or_string")]
        steps: u32,
    }

    #[test]
    fn numbers_arrive_as_numbers_or_numeric_strings() {
        let sample: Sample = serde_json::from_value(json!({
            "importance": "4", "count": 5, "hold": "0.5", "steps": "12"
        }))
        .unwrap();
        assert_eq!(sample.importance, Some(4));
        assert_eq!(sample.count, Some(5));
        assert_eq!(sample.hold, 0.5);
        assert_eq!(sample.steps, 12);

        let sample: Sample = serde_json::from_value(json!({"steps": 3.0, "count": null})).unwrap();
        assert_eq!(sample.importance, None);
        assert_eq!(sample.count, None);
        assert_eq!(sample.hold, 0.0);
        assert_eq!(sample.steps, 3);
    }

    #[test]
    fn text_that_is_not_a_number_is_still_rejected() {
        for invalid in [
            json!({"steps": "soon"}),
            json!({"steps": -1}),
            json!({"steps": 1.5}),
        ] {
            assert!(serde_json::from_value::<Sample>(invalid).is_err());
        }
        for endless in ["inf", "NaN", "1e400"] {
            assert!(
                serde_json::from_value::<Sample>(json!({"steps": 1, "hold": endless})).is_err(),
                "{endless} must not become a hold length"
            );
        }
        assert_eq!(
            serde_json::to_value(schemars::schema_for!(Sample)).unwrap()["properties"]["steps"]["type"],
            json!("integer")
        );
    }
}
