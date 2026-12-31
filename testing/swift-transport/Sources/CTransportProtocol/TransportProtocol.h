#ifndef SWIFT_TRANSPORT_PROTOCOL_H
#define SWIFT_TRANSPORT_PROTOCOL_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

uint8_t swift_transport_classify(const uint8_t *bytes, size_t count);
bool swift_transport_validate_message(const uint8_t *bytes, size_t count);
bool swift_transport_validate_ota_block(const uint8_t *bytes, size_t count, uint16_t mtu);
size_t swift_transport_resolve_characteristic(uint8_t role, const uint8_t *bytes, size_t count,
                                              uint8_t *uuid_out, size_t uuid_capacity);

#endif
