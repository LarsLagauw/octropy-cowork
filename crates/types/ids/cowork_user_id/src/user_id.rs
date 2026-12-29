//! Module defines the [CoworkUserId] and the methods to read the email
use crate::{
    cowlike::{ArcCowStr, CowLike},
    email::{Email, ReadEmailParts, email},
    error::ParseErr,
    lowercased::Lowercase,
};
use nom::{Finish, IResult, Parser, bytes::complete::tag, character::complete::char};
use serde::{Deserialize, Serialize};
use std::ops::Deref;

#[cfg(test)]
mod tests;

const COWORK_PREFIX: &str = "cowork";

/// Domain of the placeholder address an agent teammate's account gets. Agents
/// have no mailbox; `.invalid` never resolves, so nothing is ever delivered.
pub const AGENT_EMAIL_DOMAIN: &str = "agents.cowork.invalid";

fn cowork_user_id(input: &str) -> IResult<&str, CoworkUserId<ArcCowStr<'_>>> {
    let (rest, ((prefix, pipe), email)) =
        tag(COWORK_PREFIX).and(char('|')).and(email).parse(input)?;
    let email_part = email.map(|_| ());
    // add 1 for the length of char
    let email_part_offset = prefix.len() + pipe.len_utf8();
    Ok((
        rest,
        CoworkUserId {
            email_part,
            email_part_offset,
            user_id: ArcCowStr::Borrowed(input),
        },
    ))
}

/// A structure that encapsulates a cowork user id
#[derive(Clone, Copy)]
pub struct CoworkUserId<T> {
    email_part: Email<()>,
    email_part_offset: usize,
    user_id: T,
}

impl<T> std::fmt::Debug for CoworkUserId<T>
where
    T: AsRef<str>,
{
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.user_id.as_ref())
    }
}

impl<T> PartialEq for CoworkUserId<T>
where
    T: PartialEq,
{
    fn eq(&self, other: &Self) -> bool {
        // because T contains the full string, all other information is 'derived' from T
        // only compare these values
        self.user_id == other.user_id
    }
}

impl<T> Eq for CoworkUserId<T> where T: Eq {}

impl<T> std::hash::Hash for CoworkUserId<T>
where
    T: std::hash::Hash,
{
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.user_id.hash(state);
    }
}

/// The standard inner type for a [CoworkUserId]
/// This is a value which is guaranteed to be unmodified from its original input
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(try_from = "String", into = "String")]
pub struct CoworkUserIdStr<'a>(pub CoworkUserId<Lowercase<'a>>);

#[cfg(feature = "schema")]
impl<'a> utoipa::ToSchema for CoworkUserIdStr<'a> {
    fn name() -> std::borrow::Cow<'static, str> {
        std::borrow::Cow::Borrowed("CoworkUserIdStr")
    }
}

#[cfg(feature = "schema")]
impl<'a> utoipa::PartialSchema for CoworkUserIdStr<'a> {
    fn schema() -> utoipa::openapi::RefOr<utoipa::openapi::schema::Schema> {
        String::schema()
    }
}

impl<'a> std::fmt::Debug for CoworkUserIdStr<'a> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0.as_ref())
    }
}

/// Deserialize a CoworkUserId to a guaranteed borrowed lifetime from the 'de argument
#[derive(Clone, Deserialize)]
#[serde(try_from = "&str")]
pub struct BorrowedUserIdStr<'a>(#[serde(borrow)] pub CoworkUserId<ArcCowStr<'a>>);

impl<'a> std::fmt::Debug for BorrowedUserIdStr<'a> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0.as_ref())
    }
}

impl<'a> doppleganger::Primitive for CoworkUserIdStr<'a> {}

impl<'a> std::fmt::Display for CoworkUserIdStr<'a> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0.as_ref())
    }
}

impl<'a> Deref for CoworkUserIdStr<'a> {
    type Target = CoworkUserId<Lowercase<'a>>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl<'a> CoworkUserIdStr<'a> {
    /// parse the inner value from the input string
    pub fn parse_from_str(s: &'a str) -> Result<Self, ParseErr> {
        CoworkUserId::parse_from_str(s)
            .map(|id| id.lowercase())
            .map(CoworkUserIdStr)
    }
}

impl<'a> From<CoworkUserIdStr<'a>> for CoworkUserId<String> {
    fn from(value: CoworkUserIdStr<'a>) -> Self {
        CoworkUserId {
            email_part: value.email_part,
            email_part_offset: value.email_part_offset,
            user_id: value.0.user_id.as_ref().into(),
        }
    }
}

impl CoworkUserIdStr<'static> {
    /// Create a CoworkUserIdStr from an email address by prepending "cowork|"
    pub fn try_from_email(email: &str) -> Result<Self, ParseErr> {
        Self::try_from(format!("{}|{}", COWORK_PREFIX, email))
    }
}

impl TryFrom<String> for CoworkUserIdStr<'static> {
    type Error = ParseErr;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        let s = value.as_str();
        CoworkUserIdStr::try_from(s).map(CowLike::into_owned)
    }
}

impl<'a> TryFrom<&'a str> for CoworkUserIdStr<'a> {
    type Error = ParseErr;

    fn try_from(value: &'a str) -> Result<Self, Self::Error> {
        CoworkUserIdStr::parse_from_str(value)
    }
}

impl<'a> TryFrom<&'a str> for BorrowedUserIdStr<'a> {
    type Error = ParseErr;

    fn try_from(value: &'a str) -> Result<Self, Self::Error> {
        CoworkUserId::parse_from_str(value).map(BorrowedUserIdStr)
    }
}

impl<'a> From<CoworkUserIdStr<'a>> for String {
    fn from(value: CoworkUserIdStr<'a>) -> Self {
        value.0.as_ref().to_string()
    }
}

#[cfg(feature = "sqlx")]
impl<'a> sqlx::Type<sqlx::Postgres> for CoworkUserIdStr<'a> {
    fn type_info() -> sqlx::postgres::PgTypeInfo {
        <String as sqlx::Type<sqlx::Postgres>>::type_info()
    }

    fn compatible(ty: &sqlx::postgres::PgTypeInfo) -> bool {
        <String as sqlx::Type<sqlx::Postgres>>::compatible(ty)
    }
}

#[cfg(feature = "sqlx")]
impl<'a> sqlx::postgres::PgHasArrayType for CoworkUserIdStr<'a> {
    fn array_type_info() -> sqlx::postgres::PgTypeInfo {
        <String as sqlx::postgres::PgHasArrayType>::array_type_info()
    }
}

#[cfg(feature = "sqlx")]
impl<'q> sqlx::Encode<'q, sqlx::Postgres> for CoworkUserIdStr<'q> {
    fn encode_by_ref(
        &self,
        buf: &mut sqlx::postgres::PgArgumentBuffer,
    ) -> Result<sqlx::encode::IsNull, sqlx::error::BoxDynError> {
        <&str as sqlx::Encode<sqlx::Postgres>>::encode_by_ref(&self.as_ref(), buf)
    }

    fn size_hint(&self) -> usize {
        <&str as sqlx::Encode<sqlx::Postgres>>::size_hint(&self.as_ref())
    }
}

#[cfg(feature = "sqlx")]
impl<'r> sqlx::Decode<'r, sqlx::Postgres> for CoworkUserIdStr<'static> {
    fn decode(value: sqlx::postgres::PgValueRef<'r>) -> Result<Self, sqlx::error::BoxDynError> {
        let value = <String as sqlx::Decode<sqlx::Postgres>>::decode(value)?;
        CoworkUserIdStr::try_from(value).map_err(Into::into)
    }
}

impl<'a> CowLike<'a> for CoworkUserIdStr<'a> {
    type Owned<'b> = CoworkUserIdStr<'b>;

    fn into_owned(self) -> Self::Owned<'static> {
        CoworkUserIdStr(self.0.into_owned())
    }

    fn copied(&'a self) -> Self {
        CoworkUserIdStr(self.0.copied())
    }
}

impl<T> CoworkUserId<T> {
    fn map<F, U>(self, f: F) -> CoworkUserId<U>
    where
        F: FnOnce(T) -> U,
    {
        CoworkUserId {
            email_part: self.email_part,
            email_part_offset: self.email_part_offset,
            user_id: f(self.user_id),
        }
    }
}

impl<T> AsRef<str> for CoworkUserId<T>
where
    T: AsRef<str>,
{
    fn as_ref(&self) -> &str {
        self.user_id.as_ref()
    }
}

impl<T> CoworkUserId<T>
where
    T: AsRef<str>,
{
    /// return the [EmailParts] contained within self
    pub fn email_part<'a>(&'a self) -> Email<ArcCowStr<'a>> {
        let email_str = self.email_str();
        self.email_part.map(|_| ArcCowStr::Borrowed(email_str))
    }

    /// return the email as a string slice
    pub fn email_str(&self) -> &str {
        let id_str = self.user_id.as_ref();
        &id_str[self.email_part_offset..]
    }

    /// True when this user belongs to the `cowork.local` staff domain.
    ///
    /// Plus-aliases such as `name+tag@cowork.local` still match.
    pub fn is_cowork_staff(&self) -> bool {
        self.email_part()
            .domain_part()
            .eq_ignore_ascii_case("cowork.local")
    }
}

impl<'a, T> CowLike<'a> for CoworkUserId<T>
where
    T: CowLike<'a>,
{
    type Owned<'b> = CoworkUserId<T::Owned<'b>>;

    fn into_owned(self) -> CoworkUserId<T::Owned<'static>> {
        self.map(CowLike::into_owned)
    }

    fn copied(&'a self) -> Self {
        CoworkUserId {
            email_part: self.email_part,
            email_part_offset: self.email_part_offset,
            user_id: self.user_id.copied(),
        }
    }
}

impl<'a> CoworkUserId<ArcCowStr<'a>> {
    /// attempt to create a borrowed version of self from an input string
    pub fn parse_from_str(input: &'a str) -> Result<Self, ParseErr> {
        let (_, out) = cowork_user_id(input).finish().map_err(|e| e.cloned())?;
        Ok(out)
    }

    /// convert the inner email to unicode lowercase characters.
    /// This will not allocate if the inner email is already lowercase
    pub fn lowercase(self) -> CoworkUserId<Lowercase<'a>> {
        self.map(Lowercase::new)
    }
}
