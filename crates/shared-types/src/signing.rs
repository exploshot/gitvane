#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SigningFormat {
    Openpgp,
    Ssh,
    X509,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IdentityValues {
    pub name: Option<String>,
    pub email: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SigningValues {
    pub identity: IdentityValues,
    pub format: SigningFormat,
    pub key: Option<String>,
    pub commit_sign: bool,
    pub tag_sign: bool,
    pub gpg_program: Option<String>,
    pub ssh_program: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourcedSigningValue {
    pub value: Option<String>,
    pub level: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EffectiveSigningValues {
    pub name: SourcedSigningValue,
    pub email: SourcedSigningValue,
    pub format: SourcedSigningValue,
    pub key: SourcedSigningValue,
    pub commit_sign: SourcedSigningValue,
    pub tag_sign: SourcedSigningValue,
    pub gpg_program: SourcedSigningValue,
    pub ssh_program: SourcedSigningValue,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SigningSettings {
    pub global: SigningValues,
    pub local: Option<IdentityValues>,
    pub effective: Option<EffectiveSigningValues>,
}
