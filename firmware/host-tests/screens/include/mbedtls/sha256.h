// A stand-in for Mbed TLS's header of this name, so dh_core's headers can be read without Mbed
// TLS. Nothing here checks or hashes anything: dh_crypto.c is left out of this build.
#pragma once

typedef struct {
    int unused;
} mbedtls_sha256_context;
