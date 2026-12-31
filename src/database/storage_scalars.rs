//! UTC instants persist as signed 64-bit Unix milliseconds on both backends.
use chrono::{DateTime, Utc};
use nuono_plugin_orm::sea_orm;
use sea_orm::{
    ColIdx, QueryResult, TryGetError, TryGetable, Value,
    sea_query::{ArrayType, ColumnType, Nullable, ValueType, ValueTypeErr},
};

/// Storage representation. Formatting belongs at presentation boundaries.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize)]
#[serde(transparent)]
pub struct UtcMillis(DateTime<Utc>);
impl UtcMillis {
    pub fn from_millis(value: i64) -> Option<Self> {
        DateTime::from_timestamp_millis(value).map(Self)
    }
    pub fn signed_duration_since(self, other: impl Into<DateTime<Utc>>) -> chrono::Duration {
        self.0.signed_duration_since(other.into())
    }
    pub fn as_datetime(self) -> DateTime<Utc> {
        self.0
    }
}
impl std::ops::Deref for UtcMillis {
    type Target = DateTime<Utc>;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}
impl From<DateTime<Utc>> for UtcMillis {
    fn from(value: DateTime<Utc>) -> Self {
        Self(
            DateTime::from_timestamp_millis(value.timestamp_millis())
                .expect("a chrono instant fits the millisecond range"),
        )
    }
}
impl<'de> serde::Deserialize<'de> for UtcMillis {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        <DateTime<Utc> as serde::Deserialize>::deserialize(deserializer).map(Self::from)
    }
}
impl From<UtcMillis> for DateTime<Utc> {
    fn from(value: UtcMillis) -> Self {
        value.0
    }
}
impl std::fmt::Display for UtcMillis {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.timestamp_millis().fmt(f)
    }
}
impl std::ops::Add<chrono::Duration> for UtcMillis {
    type Output = Self;
    fn add(self, rhs: chrono::Duration) -> Self {
        (self.0 + rhs).into()
    }
}
impl std::ops::Sub<chrono::Duration> for UtcMillis {
    type Output = Self;
    fn sub(self, rhs: chrono::Duration) -> Self {
        (self.0 - rhs).into()
    }
}
impl std::ops::Sub<UtcMillis> for UtcMillis {
    type Output = chrono::Duration;
    fn sub(self, rhs: Self) -> Self::Output {
        self.0 - rhs.0
    }
}
impl PartialEq<DateTime<Utc>> for UtcMillis {
    fn eq(&self, other: &DateTime<Utc>) -> bool {
        self.0 == *other
    }
}
impl PartialOrd<DateTime<Utc>> for UtcMillis {
    fn partial_cmp(&self, other: &DateTime<Utc>) -> Option<std::cmp::Ordering> {
        self.0.partial_cmp(other)
    }
}
impl PartialEq<UtcMillis> for DateTime<Utc> {
    fn eq(&self, other: &UtcMillis) -> bool {
        *self == other.0
    }
}
impl PartialOrd<UtcMillis> for DateTime<Utc> {
    fn partial_cmp(&self, other: &UtcMillis) -> Option<std::cmp::Ordering> {
        self.partial_cmp(&other.0)
    }
}
impl From<UtcMillis> for Value {
    fn from(value: UtcMillis) -> Self {
        Value::BigInt(Some(value.timestamp_millis()))
    }
}
impl ValueType for UtcMillis {
    fn try_from(value: Value) -> Result<Self, ValueTypeErr> {
        Self::from_millis(<i64 as ValueType>::try_from(value)?).ok_or(ValueTypeErr)
    }
    fn type_name() -> String {
        "UtcMillis".into()
    }
    fn array_type() -> ArrayType {
        ArrayType::BigInt
    }
    fn column_type() -> ColumnType {
        ColumnType::BigInteger
    }
}
impl Nullable for UtcMillis {
    fn null() -> Value {
        Value::BigInt(None)
    }
}
impl TryGetable for UtcMillis {
    fn try_get_by<I: ColIdx>(row: &QueryResult, index: I) -> Result<Self, TryGetError> {
        let value = i64::try_get_by(row, index)?;
        Self::from_millis(value).ok_or_else(|| {
            TryGetError::DbErr(sea_orm::DbErr::Type("UTC milliseconds out of range".into()))
        })
    }
}

/// JSON keeps its application value while the database stores canonical UTF-8 text.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(transparent)]
pub struct JsonText(serde_json::Value);
impl std::ops::Deref for JsonText {
    type Target = serde_json::Value;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}
impl From<serde_json::Value> for JsonText {
    fn from(value: serde_json::Value) -> Self {
        Self(value)
    }
}
impl From<JsonText> for serde_json::Value {
    fn from(value: JsonText) -> Self {
        value.0
    }
}
impl From<JsonText> for Value {
    fn from(value: JsonText) -> Self {
        Value::String(Some(value.0.to_string()))
    }
}
impl ValueType for JsonText {
    fn try_from(value: Value) -> Result<Self, ValueTypeErr> {
        serde_json::from_str(&<String as ValueType>::try_from(value)?)
            .map(Self)
            .map_err(|_| ValueTypeErr)
    }
    fn type_name() -> String {
        "JsonText".into()
    }
    fn array_type() -> ArrayType {
        ArrayType::String
    }
    fn column_type() -> ColumnType {
        ColumnType::Text
    }
}
impl Nullable for JsonText {
    fn null() -> Value {
        Value::String(None)
    }
}
impl TryGetable for JsonText {
    fn try_get_by<I: ColIdx>(row: &QueryResult, index: I) -> Result<Self, TryGetError> {
        let text = String::try_get_by(row, index)?;
        serde_json::from_str(&text).map(Self).map_err(|error| {
            TryGetError::DbErr(sea_orm::DbErr::Type(format!(
                "stored plugin JSON is invalid: {error}"
            )))
        })
    }
}

pub trait IntoStorageTime {
    type Output;
    fn into_storage_time(self) -> Self::Output;
}
impl IntoStorageTime for DateTime<Utc> {
    type Output = UtcMillis;
    fn into_storage_time(self) -> UtcMillis {
        self.into()
    }
}
impl IntoStorageTime for UtcMillis {
    type Output = Self;
    fn into_storage_time(self) -> Self {
        self
    }
}
impl IntoStorageTime for Option<DateTime<Utc>> {
    type Output = Option<UtcMillis>;
    fn into_storage_time(self) -> Self::Output {
        self.map(Into::into)
    }
}
impl IntoStorageTime for Option<UtcMillis> {
    type Output = Self;
    fn into_storage_time(self) -> Self {
        self
    }
}
pub fn store_time<T: IntoStorageTime>(value: T) -> T::Output {
    value.into_storage_time()
}

pub trait IntoStorageJson {
    type Output;
    fn into_storage_json(self) -> Self::Output;
}
impl IntoStorageJson for serde_json::Value {
    type Output = JsonText;
    fn into_storage_json(self) -> Self::Output {
        self.into()
    }
}
impl IntoStorageJson for JsonText {
    type Output = Self;
    fn into_storage_json(self) -> Self {
        self
    }
}
impl IntoStorageJson for Option<serde_json::Value> {
    type Output = Option<JsonText>;
    fn into_storage_json(self) -> Self::Output {
        self.map(Into::into)
    }
}
impl IntoStorageJson for Option<JsonText> {
    type Output = Self;
    fn into_storage_json(self) -> Self {
        self
    }
}
pub fn store_json<T: IntoStorageJson>(value: T) -> T::Output {
    value.into_storage_json()
}

pub trait IntoApplicationTime {
    type Output;
    fn into_application_time(self) -> Self::Output;
}
impl IntoApplicationTime for UtcMillis {
    type Output = DateTime<Utc>;
    fn into_application_time(self) -> Self::Output {
        self.into()
    }
}
impl IntoApplicationTime for DateTime<Utc> {
    type Output = Self;
    fn into_application_time(self) -> Self {
        self
    }
}
impl IntoApplicationTime for Option<UtcMillis> {
    type Output = Option<DateTime<Utc>>;
    fn into_application_time(self) -> Self::Output {
        self.map(Into::into)
    }
}
impl IntoApplicationTime for Option<DateTime<Utc>> {
    type Output = Self;
    fn into_application_time(self) -> Self {
        self
    }
}
pub fn application_time<T: IntoApplicationTime>(value: T) -> T::Output {
    value.into_application_time()
}

pub trait IntoApplicationJson {
    type Output;
    fn into_application_json(self) -> Self::Output;
}
impl IntoApplicationJson for JsonText {
    type Output = serde_json::Value;
    fn into_application_json(self) -> Self::Output {
        self.into()
    }
}
impl IntoApplicationJson for serde_json::Value {
    type Output = Self;
    fn into_application_json(self) -> Self {
        self
    }
}
impl IntoApplicationJson for Option<JsonText> {
    type Output = Option<serde_json::Value>;
    fn into_application_json(self) -> Self::Output {
        self.map(Into::into)
    }
}
impl IntoApplicationJson for Option<serde_json::Value> {
    type Output = Self;
    fn into_application_json(self) -> Self {
        self
    }
}
pub fn application_json<T: IntoApplicationJson>(value: T) -> T::Output {
    value.into_application_json()
}

impl std::ops::DerefMut for JsonText {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}
impl PartialEq<serde_json::Value> for JsonText {
    fn eq(&self, other: &serde_json::Value) -> bool {
        self.0 == *other
    }
}
impl PartialEq<JsonText> for serde_json::Value {
    fn eq(&self, other: &JsonText) -> bool {
        *self == other.0
    }
}

#[cfg(test)]
mod tests {
    use super::{UtcMillis, store_time};
    use chrono::{DateTime, Utc};
    use std::cmp::Ordering;

    #[test]
    fn cross_type_comparison_preserves_exact_instant_equality_and_ordering() {
        let first = DateTime::<Utc>::from_timestamp(1_700_000_000, 123_456_789).unwrap();
        let second = DateTime::<Utc>::from_timestamp(1_700_000_000, 123_999_999).unwrap();
        let stored = UtcMillis::from(first);
        assert_ne!(first, second);
        assert_ne!(stored, first);
        assert_ne!(first, stored);
        assert_ne!(stored, second);
        assert_ne!(second, stored);
        assert_eq!(stored.partial_cmp(&first), Some(Ordering::Less));
        assert_eq!(first.partial_cmp(&stored), Some(Ordering::Greater));
        assert_eq!(stored, stored.as_datetime());
        assert_eq!(stored.as_datetime(), stored);
        // Database precision is an explicit boundary operation, never implicit equality.
        assert_eq!(store_time(first), store_time(second));
        assert_eq!(first.timestamp_subsec_nanos(), 123_456_789);
    }

    #[test]
    fn json_deserialization_normalizes_submillisecond_and_pre_epoch_instants() {
        for text in [
            "2023-11-14T22:13:20.123456789Z",
            "1969-12-31T23:59:59.999999999Z",
        ] {
            let original = DateTime::parse_from_rfc3339(text)
                .unwrap()
                .with_timezone(&Utc);
            let decoded: UtcMillis = serde_json::from_value(serde_json::json!(text)).unwrap();
            let expected = UtcMillis::from(original);
            assert_eq!(decoded, expected);
            assert_eq!(decoded.timestamp_subsec_nanos() % 1_000_000, 0);
            assert_eq!(
                serde_json::to_value(decoded).unwrap(),
                serde_json::to_value(expected.as_datetime()).unwrap()
            );
            assert_ne!(decoded, original);
        }
    }
}
