/* BitTrace arcade button controller, AVR128DA48 Curiosity Nano. */
#include <avr/io.h>
#include <avr/cpufunc.h>
#include <avr/interrupt.h>
#include <util/atomic.h>
#include <stdint.h>
#include <string.h>
#include "policy_identity.h"  /* Written into the local firmware build directory. */

enum { HELLO = 1, STEP = 2, ERROR_REPLY = 255, VERSION = 1, BOARD_ID = 1, FW_REV = 1 };
enum { BAD_VERSION = 1, BAD_REQUEST = 2, INFERENCE_REFUSED = 3 };
#define TIMER_HZ (24000000UL / 64)

extern uint8_t lander_main_decide(const uint8_t *, uint8_t *);
extern uint8_t lander_rotate_decide(const uint8_t *, uint8_t *);
extern uint8_t lander_right_decide(const uint8_t *, uint8_t *);

static volatile uint16_t overflow_count;

ISR(TCA0_OVF_vect) {
    ++overflow_count;
    TCA0.SINGLE.INTFLAGS = TCA_SINGLE_OVF_bm;
}

static uint32_t timer_ticks(void) {
    uint16_t high, low;
    ATOMIC_BLOCK(ATOMIC_RESTORESTATE) {
        high = overflow_count;
        low = TCA0.SINGLE.CNT;
        if (TCA0.SINGLE.INTFLAGS & TCA_SINGLE_OVF_bm) {
            ++high;
            low = TCA0.SINGLE.CNT;
        }
    }
    return ((uint32_t)high << 16) | low;
}

static void initialize(void) {
    _PROTECTED_WRITE(CLKCTRL.MCLKCTRLA, CLKCTRL_CLKSEL_OSCHF_gc);
    while (CLKCTRL.MCLKSTATUS & CLKCTRL_SOSC_bm) {}
    _PROTECTED_WRITE(CLKCTRL.OSCHFCTRLA, CLKCTRL_FRQSEL_24M_gc);
    while (CLKCTRL.MCLKSTATUS & CLKCTRL_SOSC_bm) {}
    _PROTECTED_WRITE(CLKCTRL.MCLKCTRLB, 0);
    PORTC.OUTSET = PIN0_bm;
    PORTC.DIRSET = PIN0_bm;
    PORTC.DIRCLR = PIN1_bm;
    PORTMUX.USARTROUTEA = (PORTMUX.USARTROUTEA & ~PORTMUX_USART1_gm) | PORTMUX_USART1_DEFAULT_gc;
    USART1.BAUD = (uint16_t)((4UL * 24000000UL + 115200UL / 2) / 115200UL);
    USART1.CTRLC = USART_CHSIZE_8BIT_gc;
    USART1.CTRLB = USART_RXEN_bm | USART_TXEN_bm;
    TCA0.SINGLE.PER = UINT16_MAX;
    TCA0.SINGLE.INTFLAGS = TCA_SINGLE_OVF_bm;
    TCA0.SINGLE.INTCTRL = TCA_SINGLE_OVF_bm;
    TCA0.SINGLE.CTRLA = TCA_SINGLE_CLKSEL_DIV64_gc | TCA_SINGLE_ENABLE_bm;
    sei();
}

static int receive(uint8_t *value) {
    if (!(USART1.STATUS & USART_RXCIF_bm))
        return 0;
    const uint8_t flags = USART1.RXDATAH;
    *value = USART1.RXDATAL;
    return (flags & (USART_FERR_bm | USART_PERR_bm | USART_BUFOVF_bm)) ? -1 : 1;
}

static uint8_t next_byte(uint8_t *value) {
    /* An interrupted packet cannot trap the next connection inside old payload. */
    const uint32_t start = timer_ticks();
    int status;
    while ((status = receive(value)) == 0) {
        if (timer_ticks() - start >= TIMER_HZ / 20)
            return 0;
    }
    return status > 0;
}

static void transmit(uint8_t value) {
    while (!(USART1.STATUS & USART_DREIF_bm)) {}
    USART1.TXDATAL = value;
}

static uint16_t crc_byte(uint16_t crc, uint8_t byte) {
    crc ^= (uint16_t)byte << 8;
    for (uint8_t bit = 0; bit < 8; ++bit)
        crc = (crc & 0x8000u) ? (uint16_t)((crc << 1) ^ 0x1021u) : (uint16_t)(crc << 1);
    return crc;
}

static void send_checked(uint8_t value, uint16_t *crc) {
    *crc = crc_byte(*crc, value);
    transmit(value);
}

static void write_u32(uint8_t *out, uint32_t value) {
    for (uint8_t i = 0; i < 4; ++i) {
        out[i] = (uint8_t)value;
        value >>= 8;
    }
}

static void reply(uint8_t kind, const uint8_t *sequence, const uint8_t *payload, uint8_t length) {
    uint16_t crc = 0xffffu;
    transmit(0xa7); transmit(0x5a);
    send_checked(VERSION, &crc); send_checked(kind, &crc);
    for (uint8_t i = 0; i < 4; ++i) send_checked(sequence[i], &crc);
    send_checked(length, &crc);
    for (uint8_t i = 0; i < length; ++i) send_checked(payload[i], &crc);
    transmit((uint8_t)crc); transmit((uint8_t)(crc >> 8));
}

static void packet(void) {
    uint8_t header[7], payload[16], byte, check_lo, check_hi;
    uint16_t crc = 0xffffu;
    for (uint8_t i = 0; i < sizeof header; ++i) {
        if (!next_byte(&header[i])) return;
        crc = crc_byte(crc, header[i]);
    }
    for (uint8_t i = 0; i < header[6]; ++i) {
        if (!next_byte(&byte)) return;
        if (i < sizeof payload) payload[i] = byte;
        crc = crc_byte(crc, byte);
    }
    if (!next_byte(&check_lo) || !next_byte(&check_hi) ||
        crc != ((uint16_t)check_hi << 8 | check_lo)) return;
    const uint8_t *sequence = header + 2;
    uint8_t error;
    if (header[0] != VERSION) {
        error = BAD_VERSION;
    } else if (header[1] == HELLO && header[6] == 0) {
        uint8_t info[38] = { BOARD_ID, FW_REV };
        write_u32(info + 2, TIMER_HZ);
        memcpy(info + 6, policy_sha256, 32);
        reply(0x81, sequence, info, sizeof info);
        return;
    } else if (header[1] == STEP && header[6] == sizeof payload) {
        uint8_t main_button, rotate, right;
        const uint32_t start = timer_ticks();
        if (lander_main_decide(payload, &main_button) &&
            lander_rotate_decide(payload + 4, &rotate) &&
            lander_right_decide(payload + 12, &right)) {
            const uint32_t elapsed = timer_ticks() - start;
            uint8_t result[5];
            result[0] = main_button | (rotate << 1) | (right << 2);
            write_u32(result + 1, elapsed);
            reply(0x82, sequence, result, sizeof result);
            return;
        }
        error = INFERENCE_REFUSED;
    } else {
        error = BAD_REQUEST;
    }
    reply(ERROR_REPLY, sequence, &error, 1);
}

int main(void) {
    initialize();
    uint8_t saw_sync = 0;
    for (;;) {
        uint8_t value;
        int status = receive(&value);
        if (status == 0) continue;
        if (status < 0) { saw_sync = 0; continue; }
        if (saw_sync && value == 0x5a) {
            packet();
            saw_sync = 0;
        } else {
            saw_sync = value == 0xa7;
        }
    }
}
