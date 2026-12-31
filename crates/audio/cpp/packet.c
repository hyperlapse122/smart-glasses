#include "even_lc3.h"
#include <string.h>

int even_open(uint32_t *handle) {
    const even_lc3_config_t config = {EVEN_LC3_DT_US, EVEN_LC3_SR_HZ,
        EVEN_LC3_CHANNELS, EVEN_LC3_FRAME_BYTES};
    return even_lc3_open(&config, handle);
}

int even_validate_packet(const even_lc3_decode_result_t *result, const uint8_t *data, size_t length) {
    if (!result || !data || (length != EVEN_LC3_PACKET_BYTES_200 &&
            length != EVEN_LC3_PACKET_BYTES_204 && length != EVEN_LC3_PACKET_BYTES_205))
        return EVEN_LC3_ERR_INVALID_ARGUMENT;
    if (result->frames != EVEN_LC3_FRAMES_PER_PACKET ||
        result->raw_bytes != length || result->stream_bytes != EVEN_LC3_STREAM_BYTES ||
        result->metadata_bytes != length - EVEN_LC3_STREAM_BYTES ||
        result->pcm_bytes != sizeof(result->pcm) || result->error_frames ||
        memcmp(data, result->raw, length) != 0 ||
        memcmp(data, result->stream, result->stream_bytes) != 0 ||
        memcmp(data + result->stream_bytes, result->metadata, result->metadata_bytes) != 0)
        return EVEN_LC3_ERR_NATIVE_ERROR;
    unsigned ok = 0, plc = 0;
    for (size_t index = 0; index < EVEN_LC3_FRAMES_PER_PACKET; ++index) {
        switch (result->frame_status[index]) {
            case EVEN_LC3_FRAME_OK: ++ok; break;
            case EVEN_LC3_FRAME_PLC: ++plc; break;
            default: return EVEN_LC3_ERR_DECODE_FAILED;
        }
    }
    if (ok != result->ok_frames || plc != result->plc_frames)
        return EVEN_LC3_ERR_NATIVE_ERROR;
    return EVEN_LC3_OK;
}

int even_decode(uint32_t handle, const uint8_t *data, size_t length,
                uint8_t *pcm, size_t pcm_size, uint8_t *statuses, size_t count) {
    even_lc3_decode_result_t result;
    if (pcm_size != sizeof(result.pcm) || count != sizeof(result.frame_status))
        return EVEN_LC3_ERR_INVALID_LENGTH;
    int err = even_lc3_decode_packet(handle, data, length, &result);
    if (err == EVEN_LC3_OK) {
        err = even_validate_packet(&result, data, length);
        if (err != EVEN_LC3_OK) return err;
        memcpy(pcm, result.pcm, sizeof(result.pcm));
        memcpy(statuses, result.frame_status, sizeof(result.frame_status));
    }
    return err;
}
