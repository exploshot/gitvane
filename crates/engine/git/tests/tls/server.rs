use openssl::{
    asn1::Asn1Time,
    bn::BigNum,
    hash::MessageDigest,
    pkey::{PKey, Private},
    rsa::Rsa,
    ssl::{SslAcceptor, SslMethod},
    x509::{
        X509, X509NameBuilder,
        extension::{BasicConstraints, SubjectAlternativeName},
    },
};
use std::{
    io::{Read, Write},
    net::TcpStream,
};

pub(crate) fn read_headers(stream: &mut openssl::ssl::SslStream<TcpStream>) -> Vec<u8> {
    let mut data = Vec::new();
    let mut byte = [0];
    while !data.ends_with(b"\r\n\r\n") {
        match stream.read(&mut byte) {
            Ok(0) | Err(_) => return data,
            Ok(_) => data.push(byte[0]),
        }
        assert!(data.len() < 32_768);
    }
    data
}
pub(crate) fn read_request(stream: &mut openssl::ssl::SslStream<TcpStream>) -> Vec<u8> {
    let mut data = read_headers(stream);
    if !data.ends_with(b"\r\n\r\n") {
        return data;
    }
    let headers = String::from_utf8(data.clone()).unwrap();
    if headers.to_ascii_lowercase().contains("expect: 100-continue") {
        stream.write_all(b"HTTP/1.1 100 Continue\r\n\r\n").unwrap();
        stream.flush().unwrap();
    }
    if headers.to_ascii_lowercase().contains("transfer-encoding: chunked") {
        loop {
            let size_line = read_line(stream);
            let size_text = std::str::from_utf8(&size_line).unwrap().trim();
            let size = usize::from_str_radix(size_text.split(';').next().unwrap(), 16).unwrap();
            assert!(size <= 1_048_576, "fixture chunk bound");
            if size == 0 {
                while read_line(stream) != b"\r\n" {}
                break;
            }
            let mut body = vec![0; size];
            stream.read_exact(&mut body).unwrap();
            data.extend(body);
            assert_eq!(read_line(stream), b"\r\n");
            assert!(data.len() <= 4_194_304, "fixture request bound");
        }
    } else if let Some(length) = headers.lines().find_map(|line| {
        line.to_ascii_lowercase()
            .strip_prefix("content-length:")
            .map(|value| value.trim().parse::<usize>().unwrap())
    }) {
        assert!(length <= 4_194_304, "fixture request bound");
        let mut body = vec![0; length];
        stream.read_exact(&mut body).unwrap();
        data.extend(body);
    }
    data
}
fn read_line(stream: &mut openssl::ssl::SslStream<TcpStream>) -> Vec<u8> {
    let mut line = Vec::new();
    let mut byte = [0];
    while !line.ends_with(b"\r\n") {
        stream.read_exact(&mut byte).unwrap();
        line.push(byte[0]);
        assert!(line.len() < 32_768, "fixture line bound");
    }
    line
}

pub(crate) fn tls_acceptor(cert: &X509, key: &PKey<Private>) -> SslAcceptor {
    let mut acceptor = SslAcceptor::mozilla_intermediate(SslMethod::tls()).unwrap();
    acceptor.set_private_key(key).unwrap();
    acceptor.set_certificate(cert).unwrap();
    acceptor.check_private_key().unwrap();
    acceptor.build()
}
pub(crate) fn identity() -> (X509, PKey<Private>) {
    issued_identity("localhost", None)
}
pub(crate) fn issued_identity(
    subject: &str,
    issuer: Option<(&X509, &PKey<Private>)>,
) -> (X509, PKey<Private>) {
    let key = PKey::from_rsa(Rsa::generate(2048).unwrap()).unwrap();
    let mut name = X509NameBuilder::new().unwrap();
    name.append_entry_by_text("CN", subject).unwrap();
    let name = name.build();
    let mut cert = X509::builder().unwrap();
    cert.set_version(2).unwrap();
    cert.set_serial_number(&BigNum::from_u32(1).unwrap().to_asn1_integer().unwrap()).unwrap();
    cert.set_subject_name(&name).unwrap();
    cert.set_issuer_name(issuer.map_or(name.as_ref(), |(ca, _)| ca.subject_name())).unwrap();
    cert.set_pubkey(&key).unwrap();
    cert.set_not_before(&Asn1Time::days_from_now(0).unwrap()).unwrap();
    cert.set_not_after(&Asn1Time::days_from_now(1).unwrap()).unwrap();
    let constraints = if issuer.is_some() {
        BasicConstraints::new().critical().build().unwrap()
    } else {
        BasicConstraints::new().critical().ca().build().unwrap()
    };
    cert.append_extension(constraints).unwrap();
    let san = SubjectAlternativeName::new()
        .dns("localhost")
        .ip("127.0.0.1")
        .build(&cert.x509v3_context(None, None))
        .unwrap();
    cert.append_extension(san).unwrap();
    cert.sign(issuer.map_or(&key, |(_, signing_key)| signing_key), MessageDigest::sha256())
        .unwrap();
    (cert.build(), key)
}
