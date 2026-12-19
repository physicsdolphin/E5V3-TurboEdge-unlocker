; ser8989_RAWTurboHack.bin — reconstructed source (research / interoperability
; documentation). Reconstructed from binary analysis of the 118-byte 16-bit
; blob shipped in S3TurboTool v1.53 (`RAWTurboHack/ser8989_RAWTurboHack.bin`);
; full analysis in docs/ser8989-re.md §11. Assembling this file produces a
; byte-identical image of the original (verified; no original code or
; binaries are distributed by this repository — this listing is the
; specification derived from them, same as the rest of the report).
;
; Shape: 16-bit, position-independent, register-only. No memory, no stack,
; no segment setup, no return — the injector places it inside a 16-bit
; execution path (bootblock/legacy hook) so the flow runs straight through
; it. Single package (boot BSP): every MSR here is package-scoped, so one
; core programs the whole boot socket; the second socket is unreachable
; from this carrier.
;
; Knob model (identical to the DXE driver, docs/ser8989-re.md §6): five
; knob writes are assembled as `90 90` (disabled, stock). The S3TurboTool
; GUI enables one by writing `0F 30` over the two NOPs and rewriting the
; imm32 payload in front of it. The turbo-unlock and OC-lock writes are
; enabled in the stock image.
;
; Build (needs NASM):  nasm -f bin rawturbohack-recon.asm -o rawturbohack.bin

BITS 16
CPU 686                                 ; rdmsr/wrmsr/bts (66-prefixed in 16-bit)

; --- MSR indices ---------------------------------------------------------
%define MSR_OC_MAILBOX                  0x150
%define MSR_UNCORE_RATIO_LIMIT          0x620
%define MSR_TURBO_RATIO_LIMIT           0x1AD
%define MSR_TURBO_RATIO_LIMIT_2         0x1AE
%define MSR_TURBO_RATIO_ACTIVATION      0x1AF
%define MSR_FLEX_RATIO                  0x194
%define OC_LOCK_BIT                     20              ; bts index; = 1 << 20

; --- OC-mailbox commands (EDX = cmd, EAX = data) -------------------------
%define OC_CMD_CORE_OFFSET              0x80000011
%define OC_CMD_CACHE_OFFSET             0x80000211
%define OC_CMD_SA_OFFSET                0x80000311
%define OC_CMD_VCCIN                    0x80000013

; --- payloads (stock values) ---------------------------------------------
%define OFFSET_40MV_QUANTA              0xFAE00000      ; -40 mV, §5.1 quanta table
%define OFFSET_5MV_QUANTA               0xFF400000      ;  -5 mV
%define VCCIN_1850MV                    0x773           ; 1850 mV, §5.2, no FIVR-bug bit
%define UNCORE_MIN18_MAX30              0x121E          ; low dword = max | (min << 8)
%define RATIO_LANES_MAX                 0xFFFFFFFF      ; every lane = 0xFF (unlock)

%macro MWR_OR_NOP 0                     ; knob switch: `90 90` in stock
        nop
        nop
%endmacro

        mov     ecx, MSR_OC_MAILBOX
        mov     eax, OFFSET_40MV_QUANTA
        mov     edx, OC_CMD_CACHE_OFFSET
        MWR_OR_NOP                              ; cache offset -40 mV

        mov     eax, OFFSET_40MV_QUANTA
        mov     edx, OC_CMD_CORE_OFFSET
        MWR_OR_NOP                              ; core offset -40 mV

        mov     eax, OFFSET_5MV_QUANTA
        mov     edx, OC_CMD_SA_OFFSET
        MWR_OR_NOP                              ; SA offset -5 mV

        mov     eax, VCCIN_1850MV
        mov     edx, OC_CMD_VCCIN
        MWR_OR_NOP                              ; VCCIN, fire-and-forget (no status)

        mov     ecx, MSR_UNCORE_RATIO_LIMIT
        rdmsr                                   ; EDX:EAX = current; EDX kept = high dword
        mov     eax, UNCORE_MIN18_MAX30         ; new low dword (MsrWriteLowPreserveHigh)
        MWR_OR_NOP                              ; uncore min 18 / max 30

        mov     eax, RATIO_LANES_MAX            ; every ratio lane = 0xFF
        mov     edx, eax
        mov     ecx, MSR_TURBO_RATIO_LIMIT
        wrmsr                                   ; stock: enabled (the unlock)
        inc     ecx                             ; MSR_TURBO_RATIO_LIMIT_2
        wrmsr                                   ; stock: enabled
        inc     ecx                             ; MSR_TURBO_RATIO_ACTIVATION; 0xFF sets bit 63
        wrmsr                                   ; stock: enabled (arms the table)

        mov     ecx, MSR_FLEX_RATIO
        rdmsr
        bts     eax, OC_LOCK_BIT                ; OC lock, sticky until power removal
        wrmsr                                   ; stock: enabled

        ; no return: 118 bytes end here; the injector must arrange for the
        ; surrounding 16-bit flow to continue from (or after) this point
