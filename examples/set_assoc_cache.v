// GENERATED FILE -- DO NOT EDIT BY HAND
//
// Regenerate with: ddl build examples/set_assoc_cache.ddl -o examples/set_assoc_cache.v
//
// Verilog-2005. No `$clog2`, no width casts in expressions and no
// function calls: all three make GowinSynthesis exit with an empty log.

module hash_index__u16__16 (
    input  [15:0] key,
    output [3:0]  result
);

  wire [19:0] padded = {{4{1'b0}}, key};
  wire [19:0] n14 = padded >> 1'b0;
  wire [19:0] n20 = padded >> 3'd4;
  wire [19:0] n26 = padded >> 4'd8;
  wire [19:0] n32 = padded >> 4'hC;

  assign result = ((((4'd0 ^ (n14[3:0])) ^ (n20[3:0])) ^ (n26[3:0])) ^ (n32[3:0]));

endmodule

module TreePlru__4__touch (
    input  [2:0] self,
    output [2:0] self_out,
    input  [1:0] way
);

  wire [1:0] n10 = way >> 1'b1;
  wire b = n10[0];
  wire [2:0] mask = ({{2{1'b0}}, 1'b1}) << 4'd0;
  wire [2:0] n22 = b ? {(self[2:0] & (~mask))} : {(self[2:0] | mask)};
  wire [1:0] n35 = way >> 1'b0;
  wire b_1 = n35[0];
  wire [2:0] mask_1 = ({{2{1'b0}}, 1'b1}) << (((4'd0 << 1'b1) + 4'd1) + ({{3{1'b0}}, b}));

  assign self_out = (b_1 ? {(n22[2:0] & (~mask_1))} : {(n22[2:0] | mask_1)});

endmodule

module TreePlru__4__victim (
    input  [2:0] self,
    output [1:0] result
);

  wire [2:0] n10 = self[2:0] >> 4'd0;
  wire dir = n10[0];
  wire [2:0] n25 = self[2:0] >> (((4'd0 << 1'b1) + 4'd1) + ({{3{1'b0}}, dir}));
  wire dir_1 = n25[0];

  assign result = ((((2'd0 << 1'b1) | ({{1{1'b0}}, dir})) << 1'b1) | ({{1{1'b0}}, dir_1}));

endmodule

module SetAssocServer__u16__u32__16__4 (
    input         clk,
    input         rst_n,
    input  [1:0]  req_wsalt,
    output [1:0]  req_rsalt,
    input  [99:0] req_data,
    output [1:0]  rsp_wsalt,
    input  [1:0]  rsp_rsalt,
    output [67:0] rsp_data
);

  reg [4:0] state;
  reg [1:0] req_rsalt_q;
  reg [33:0] rsp_e0;
  reg [33:0] rsp_e1;
  reg [1:0] rsp_wsalt_q;
  reg rd_valid_s7;
  reg rd_valid_s11;
  reg rd_valid_s19;
  reg [15:0] _local0_k_r;
  reg [47:0] e_r;
  reg [15:0] k_r;
  reg [15:0] __s0_key_r;
  reg [3:0] __s0_s_r;
  reg [3:0] __s0_vmask_r;
  reg [31:0] v_r;
  reg [191:0] __s0_row_r;
  reg [1:0] __s0_way_r;
  reg [15:0] __s1_key_r;
  reg [191:0] __s1_row_init_r;
  reg [3:0] __s1_s_r;
  reg [31:0] __s1_val_r;
  reg [3:0] __s1_vmask_r;
  reg [15:0] __s2_key_r;
  reg [3:0] __s2_s_r;
  reg [3:0] __s2_vmask_r;
  reg [191:0] __s2_row_r;
  reg [1:0] __s2_h_way_r;
  reg [32:0] __s0_ret;
  reg [3:0] __s0_hits;
  reg [127:0] __s0_vals;
  reg [2:0] __s0_p;
  reg [191:0] __s1_row;
  reg [2:0] __s1_p;
  reg [3:0] __s1_hits;
  reg __s2_ret;
  reg [3:0] __s2_hits;

  reg [3:0] cache__valid [0:15];
  integer cache__valid_ix;
  reg [191:0] cache__entries [0:15];
  reg [191:0] cache__entries_q;
  reg [2:0] cache__plru [0:15];
  integer cache__plru_ix;

  wire req_empty = req_wsalt == req_rsalt_q;
  wire req_ridx = req_rsalt_q[0] ^ req_rsalt_q[1];
  wire [49:0] req_item = req_ridx ? req_data[99:50] : req_data[49:0];
  wire rsp_full = rsp_wsalt_q == (~rsp_rsalt);
  wire n29 = !rsp_full;
  wire rsp_widx = rsp_wsalt_q[0] ^ rsp_wsalt_q[1];
  wire in_s0 = state == 5'd0;
  wire in_s1 = state == 5'd1;
  wire in_s2 = state == 5'd2;
  wire in_s3 = state == 5'd3;
  wire in_s4 = state == 5'd4;
  wire in_s5 = state == 5'd5;
  wire in_s6 = state == 5'd6;
  wire in_s7 = state == 5'd7;
  wire in_s8 = state == 5'd8;
  wire in_s9 = state == 5'd9;
  wire in_s10 = state == 5'hA;
  wire in_s11 = state == 5'hB;
  wire in_s12 = state == 5'hC;
  wire in_s13 = state == 5'hD;
  wire in_s14 = state == 5'hE;
  wire in_s15 = state == 5'hF;
  wire in_s16 = state == 5'h10;
  wire in_s17 = state == 5'h11;
  wire in_s18 = state == 5'h12;
  wire in_s19 = state == 5'h13;
  wire in_s20 = state == 5'h14;
  wire in_s21 = state == 5'h15;
  wire in_s22 = state == 5'h16;
  wire in_s23 = state == 5'h17;
  wire fire_s0 = in_s0 & (!req_empty);
  wire fire_s5 = in_s5 & n29;
  wire fire_s6 = in_s6 & n29;
  wire fire_s12 = in_s12 & n29;
  wire fire_s17 = in_s17 & n29;
  wire fire_s18 = in_s18 & n29;
  wire fire_s23 = in_s23 & n29;
  wire [1:0] sel_s0 = req_item[49:48];
  wire [15:0] k = req_item[47:32];
  wire [15:0] _local0_k = req_item[47:32];
  wire [19:0] padded = {{4{1'b0}}, __s0_key_r};
  wire [19:0] n118 = padded >> 1'b0;
  wire [19:0] n124 = padded >> 3'd4;
  wire [19:0] n130 = padded >> 4'd8;
  wire [19:0] n136 = padded >> 4'hC;
  wire [3:0] __s0_s = (((4'd0 ^ (n118[3:0])) ^ (n124[3:0])) ^ (n130[3:0])) ^ (n136[3:0]);
  wire [3:0] __s0_vmask = cache__valid[__s0_s];
  wire branch_s2 = __s0_vmask == 4'd0;
  wire [191:0] n149 = cache__entries_q;
  wire [191:0] __s0_row_live = rd_valid_s7 ? n149 : __s0_row_r;
  wire [3:0] __s0_hits_1 = 4'd0;
  wire [127:0] __s0_vals_1 = 128'd0;
  wire [3:0] n158 = __s0_vmask_r >> 1'b0;
  wire [47:0] n160 = __s0_row_live[47:0];
  wire [3:0] n165 = {__s0_hits_1[3:1], ((n158[0]) & (n160[47:32] == __s0_key_r))};
  wire [47:0] n166 = __s0_row_live[47:0];
  wire [127:0] n169 = {__s0_vals_1[127:32], n166[31:0]};
  wire [3:0] n171 = __s0_vmask_r >> 1'b1;
  wire [47:0] n173 = __s0_row_live[95:48];
  wire [3:0] n179 = {n165[3:2], ((n171[0]) & (n173[47:32] == __s0_key_r)), n165[0]};
  wire [47:0] n180 = __s0_row_live[95:48];
  wire [127:0] n184 = {n169[127:64], n180[31:0], n169[31:0]};
  wire [3:0] n186 = __s0_vmask_r >> 2'd2;
  wire [47:0] n188 = __s0_row_live[143:96];
  wire [3:0] n194 = {n179[3], ((n186[0]) & (n188[47:32] == __s0_key_r)), n179[1:0]};
  wire [47:0] n195 = __s0_row_live[143:96];
  wire [127:0] n199 = {n184[127:96], n195[31:0], n184[63:0]};
  wire [3:0] n201 = __s0_vmask_r >> 2'd3;
  wire [47:0] n203 = __s0_row_live[191:144];
  wire [3:0] n208 = {((n201[0]) & (n203[47:32] == __s0_key_r)), n194[2:0]};
  wire [47:0] n209 = __s0_row_live[191:144];
  wire n213 = n208[0];
  wire n214 = n208[1];
  wire n215 = n208[2];
  wire n216 = n208[3];
  wire n217 = n213 | n214;
  wire n220 = n215 | n216;
  wire branch_s8 = n217 | n220;
  wire [1:0] __s0_way = {((!n217) & n220), (n217 ? ((!n213) & n214) : ((!n215) & n216))};
  wire [2:0] __s0_p_1 = cache__plru[__s0_s_r];
  wire [1:0] n242 = __s0_way_r >> 1'b1;
  wire b = n242[0];
  wire [2:0] mask = ({{2{1'b0}}, 1'b1}) << 4'd0;
  wire [2:0] n254 = b ? {(__s0_p_1[2:0] & (~mask))} : {(__s0_p_1[2:0] | mask)};
  wire [1:0] n267 = __s0_way_r >> 1'b0;
  wire b_1 = n267[0];
  wire [2:0] mask_1 = ({{2{1'b0}}, 1'b1}) << (((4'd0 << 1'b1) + 4'd1) + ({{3{1'b0}}, b}));
  wire [2:0] n279 = b_1 ? {(n254[2:0] & (~mask_1))} : {(n254[2:0] | mask_1)};
  wire sel_s4 = __s0_ret[32];
  wire [31:0] v = __s0_ret[31:0];
  wire [15:0] __s1_key = e_r[47:32];
  wire [31:0] __s1_val = e_r[31:0];
  wire [19:0] padded_1 = {{4{1'b0}}, __s1_key};
  wire [19:0] n343 = padded_1 >> 1'b0;
  wire [19:0] n349 = padded_1 >> 3'd4;
  wire [19:0] n355 = padded_1 >> 4'd8;
  wire [19:0] n361 = padded_1 >> 4'hC;
  wire [3:0] __s1_s = (((4'd0 ^ (n343[3:0])) ^ (n349[3:0])) ^ (n355[3:0])) ^ (n361[3:0]);
  wire [3:0] __s1_vmask = cache__valid[__s1_s];
  wire [191:0] n365 = cache__entries_q;
  wire [191:0] __s1_row_init_live = rd_valid_s11 ? n365 : __s1_row_init_r;
  wire [2:0] __s1_p_1 = cache__plru[__s1_s_r];
  wire [3:0] __s1_hits_1 = 4'd0;
  wire [3:0] n378 = __s1_vmask_r >> 1'b0;
  wire [47:0] n380 = __s1_row_init_live[47:0];
  wire [3:0] n385 = {__s1_hits_1[3:1], ((n378[0]) & (n380[47:32] == __s1_key_r))};
  wire [3:0] n387 = __s1_vmask_r >> 1'b1;
  wire [47:0] n389 = __s1_row_init_live[95:48];
  wire [3:0] n395 = {n385[3:2], ((n387[0]) & (n389[47:32] == __s1_key_r)), n385[0]};
  wire [3:0] n397 = __s1_vmask_r >> 2'd2;
  wire [47:0] n399 = __s1_row_init_live[143:96];
  wire [3:0] n405 = {n395[3], ((n397[0]) & (n399[47:32] == __s1_key_r)), n395[1:0]};
  wire [3:0] n407 = __s1_vmask_r >> 2'd3;
  wire [47:0] n409 = __s1_row_init_live[191:144];
  wire [3:0] n414 = {((n407[0]) & (n409[47:32] == __s1_key_r)), n405[2:0]};
  wire n415 = n414[0];
  wire n416 = n414[1];
  wire n417 = n414[2];
  wire n418 = n414[3];
  wire n419 = n415 | n416;
  wire n422 = n417 | n418;
  wire __s1_found = n419 | n422;
  wire [1:0] __s1_h_way = {((!n419) & n422), (n419 ? ((!n415) & n416) : ((!n417) & n418))};
  wire [3:0] n430 = ~__s1_vmask_r;
  wire n431 = n430[0];
  wire n432 = n430[1];
  wire n433 = n430[2];
  wire n434 = n430[3];
  wire n435 = n431 | n432;
  wire n438 = n433 | n434;
  wire __s1_has_empty = n435 | n438;
  wire [1:0] __s1_e_way = {((!n435) & n438), (n435 ? ((!n431) & n432) : ((!n433) & n434))};
  wire [2:0] n455 = __s1_p_1[2:0] >> 4'd0;
  wire dir = n455[0];
  wire [2:0] n470 = __s1_p_1[2:0] >> (((4'd0 << 1'b1) + 4'd1) + ({{3{1'b0}}, dir}));
  wire dir_1 = n470[0];
  wire [1:0] __s1_target = __s1_found ? __s1_h_way : (__s1_has_empty ? __s1_e_way : ((((2'd0 << 1'b1) | ({{1{1'b0}}, dir})) << 1'b1) | ({{1{1'b0}}, dir_1})));
  wire [47:0] n485 = {__s1_key_r, __s1_val_r};
  wire [191:0] n502 = {((__s1_target == 2'd3) ? n485 : __s1_row_init_live[191:144]), ((__s1_target == 2'd2) ? n485 : __s1_row_init_live[143:96]), ((__s1_target == 2'd1) ? n485 : __s1_row_init_live[95:48]), ((__s1_target == 2'd0) ? n485 : __s1_row_init_live[47:0])};
  wire [1:0] n511 = __s1_target >> 1'b1;
  wire b_2 = n511[0];
  wire [2:0] mask_2 = ({{2{1'b0}}, 1'b1}) << 4'd0;
  wire [2:0] n523 = b_2 ? {(__s1_p_1[2:0] & (~mask_2))} : {(__s1_p_1[2:0] | mask_2)};
  wire [1:0] n536 = __s1_target >> 1'b0;
  wire b_3 = n536[0];
  wire [2:0] mask_3 = ({{2{1'b0}}, 1'b1}) << (((4'd0 << 1'b1) + 4'd1) + ({{3{1'b0}}, b_2}));
  wire [2:0] n548 = b_3 ? {(n523[2:0] & (~mask_3))} : {(n523[2:0] | mask_3)};
  wire [19:0] padded_2 = {{4{1'b0}}, __s2_key_r};
  wire [19:0] n587 = padded_2 >> 1'b0;
  wire [19:0] n593 = padded_2 >> 3'd4;
  wire [19:0] n599 = padded_2 >> 4'd8;
  wire [19:0] n605 = padded_2 >> 4'hC;
  wire [3:0] __s2_s = (((4'd0 ^ (n587[3:0])) ^ (n593[3:0])) ^ (n599[3:0])) ^ (n605[3:0]);
  wire [3:0] __s2_vmask = cache__valid[__s2_s];
  wire branch_s14 = __s2_vmask == 4'd0;
  wire [191:0] n618 = cache__entries_q;
  wire [191:0] __s2_row_live = rd_valid_s19 ? n618 : __s2_row_r;
  wire [3:0] __s2_hits_1 = 4'd0;
  wire [3:0] n626 = __s2_vmask_r >> 1'b0;
  wire [47:0] n628 = __s2_row_live[47:0];
  wire [3:0] n633 = {__s2_hits_1[3:1], ((n626[0]) & (n628[47:32] == __s2_key_r))};
  wire [3:0] n635 = __s2_vmask_r >> 1'b1;
  wire [47:0] n637 = __s2_row_live[95:48];
  wire [3:0] n643 = {n633[3:2], ((n635[0]) & (n637[47:32] == __s2_key_r)), n633[0]};
  wire [3:0] n645 = __s2_vmask_r >> 2'd2;
  wire [47:0] n647 = __s2_row_live[143:96];
  wire [3:0] n653 = {n643[3], ((n645[0]) & (n647[47:32] == __s2_key_r)), n643[1:0]};
  wire [3:0] n655 = __s2_vmask_r >> 2'd3;
  wire [47:0] n657 = __s2_row_live[191:144];
  wire [3:0] n662 = {((n655[0]) & (n657[47:32] == __s2_key_r)), n653[2:0]};
  wire n663 = n662[0];
  wire n664 = n662[1];
  wire n665 = n662[2];
  wire n666 = n662[3];
  wire n667 = n663 | n664;
  wire n670 = n665 | n666;
  wire __s2_found = n667 | n670;
  wire [1:0] __s2_h_way = {((!n667) & n670), (n667 ? ((!n663) & n664) : ((!n665) & n666))};
  wire branch_s20 = !__s2_found;
  wire rsp_take = ((((fire_s5 | fire_s6) | fire_s12) | fire_s17) | fire_s18) | fire_s23;
  wire [33:0] n725 = in_s23 ? 34'h200000000 : (in_s18 ? 34'h100000000 : (in_s17 ? 34'h200000000 : (in_s12 ? 34'h200000000 : (in_s6 ? 34'h100000000 : {2'd0, v_r}))));
  reg [4:0] n795;
  reg [4:0] n809;
  wire n890 = (in_s7 | in_s11) | in_s19;
  wire [3:0] n891 = in_s19 ? __s2_s_r : (in_s11 ? __s1_s : __s0_s_r);

  always @* begin
    case (sel_s4)
      1'b1: n795 = 5'd5;
      default: n795 = 5'd6;
    endcase
  end

  always @* begin
    case (sel_s0)
      2'd0: n809 = 5'd1;
      2'd1: n809 = 5'hB;
      2'd2: n809 = 5'hD;
      default: n809 = 5'h17;
    endcase
  end

  assign req_rsalt = req_rsalt_q;
  assign rsp_wsalt = rsp_wsalt_q;
  assign rsp_data = {rsp_e1, rsp_e0};

  always @(posedge clk) begin
    if (!rst_n) begin
      state <= 5'd0;
      req_rsalt_q <= 2'd0;
      rsp_e0 <= 34'd0;
      rsp_e1 <= 34'd0;
      rsp_wsalt_q <= 2'd0;
      rd_valid_s7 <= 1'b0;
      rd_valid_s11 <= 1'b0;
      rd_valid_s19 <= 1'b0;
      _local0_k_r <= 16'd0;
      e_r <= 48'd0;
      k_r <= 16'd0;
      __s0_key_r <= 16'd0;
      __s0_s_r <= 4'd0;
      __s0_vmask_r <= 4'd0;
      v_r <= 32'd0;
      __s0_row_r <= 192'd0;
      __s0_way_r <= 2'd0;
      __s1_key_r <= 16'd0;
      __s1_row_init_r <= 192'd0;
      __s1_s_r <= 4'd0;
      __s1_val_r <= 32'd0;
      __s1_vmask_r <= 4'd0;
      __s2_key_r <= 16'd0;
      __s2_s_r <= 4'd0;
      __s2_vmask_r <= 4'd0;
      __s2_row_r <= 192'd0;
      __s2_h_way_r <= 2'd0;
      __s0_ret <= 33'd0;
      __s0_hits <= 4'd0;
      __s0_vals <= 128'd0;
      __s0_p <= 3'd0;
      __s1_row <= 192'd0;
      __s1_p <= 3'd0;
      __s1_hits <= 4'd0;
      __s2_ret <= 1'b0;
      __s2_hits <= 4'd0;
    end else begin
      state <= ((((((((((((((((((((((((fire_s0 | in_s1) | in_s2) | in_s3) | in_s4) | fire_s5) | fire_s6) | in_s7) | in_s8) | in_s9) | in_s10) | in_s11) | fire_s12) | in_s13) | in_s14) | in_s15) | in_s16) | fire_s17) | fire_s18) | in_s19) | in_s20) | in_s21) | in_s22) | fire_s23) ? (fire_s0 ? n809 : (in_s1 ? 5'd2 : (in_s2 ? (branch_s2 ? 5'd3 : 5'd7) : (in_s3 ? 5'd4 : (in_s4 ? n795 : (fire_s5 ? 5'd0 : (fire_s6 ? 5'd0 : (in_s7 ? 5'd8 : (in_s8 ? (branch_s8 ? 5'd9 : 5'hA) : (in_s9 ? 5'd4 : (in_s10 ? 5'd4 : (in_s11 ? 5'hC : (fire_s12 ? 5'd0 : (in_s13 ? 5'hE : (in_s14 ? (branch_s14 ? 5'hF : 5'h13) : (in_s15 ? 5'h10 : (in_s16 ? (__s2_ret ? 5'h11 : 5'h12) : (fire_s17 ? 5'd0 : (fire_s18 ? 5'd0 : (in_s19 ? 5'h14 : (in_s20 ? (branch_s20 ? 5'h15 : 5'h16) : (in_s21 ? 5'h10 : (in_s22 ? 5'h10 : (fire_s23 ? 5'd0 : 5'd0)))))))))))))))))))))))) : state);
      req_rsalt_q <= (fire_s0 ? (req_rsalt_q ^ (req_ridx ? 2'd2 : 2'd1)) : req_rsalt_q);
      rsp_e0 <= ((rsp_take & (!rsp_widx)) ? n725 : rsp_e0);
      rsp_e1 <= ((rsp_take & rsp_widx) ? n725 : rsp_e1);
      rsp_wsalt_q <= (rsp_take ? (rsp_wsalt_q ^ (rsp_widx ? 2'd2 : 2'd1)) : rsp_wsalt_q);
      rd_valid_s7 <= in_s7;
      rd_valid_s11 <= in_s11;
      rd_valid_s19 <= in_s19;
      _local0_k_r <= (fire_s0 ? _local0_k : _local0_k_r);
      e_r <= (fire_s0 ? req_item[47:0] : e_r);
      k_r <= (fire_s0 ? k : k_r);
      __s0_key_r <= (in_s1 ? k_r : __s0_key_r);
      __s0_s_r <= (in_s2 ? __s0_s : __s0_s_r);
      __s0_vmask_r <= (in_s2 ? __s0_vmask : __s0_vmask_r);
      v_r <= (in_s4 ? v : v_r);
      __s0_row_r <= (rd_valid_s7 ? n149 : __s0_row_r);
      __s0_way_r <= (in_s8 ? __s0_way : __s0_way_r);
      __s1_key_r <= (in_s11 ? __s1_key : __s1_key_r);
      __s1_row_init_r <= (rd_valid_s11 ? n365 : __s1_row_init_r);
      __s1_s_r <= (in_s11 ? __s1_s : __s1_s_r);
      __s1_val_r <= (in_s11 ? __s1_val : __s1_val_r);
      __s1_vmask_r <= (in_s11 ? __s1_vmask : __s1_vmask_r);
      __s2_key_r <= (in_s13 ? _local0_k_r : __s2_key_r);
      __s2_s_r <= (in_s14 ? __s2_s : __s2_s_r);
      __s2_vmask_r <= (in_s14 ? __s2_vmask : __s2_vmask_r);
      __s2_row_r <= (rd_valid_s19 ? n618 : __s2_row_r);
      __s2_h_way_r <= (in_s20 ? __s2_h_way : __s2_h_way_r);
      __s0_ret <= (in_s10 ? 33'd0 : (in_s9 ? {1'b1, (((__s0_hits[0] ? __s0_vals[31:0] : 32'd0) | (__s0_hits[1] ? __s0_vals[63:32] : 32'd0)) | ((__s0_hits[2] ? __s0_vals[95:64] : 32'd0) | (__s0_hits[3] ? __s0_vals[127:96] : 32'd0)))} : (in_s3 ? 33'd0 : (in_s1 ? 33'd0 : __s0_ret))));
      __s0_hits <= (in_s8 ? n208 : __s0_hits);
      __s0_vals <= (in_s8 ? {n209[31:0], n199[95:0]} : __s0_vals);
      __s0_p <= (in_s9 ? n279 : __s0_p);
      __s1_row <= (fire_s12 ? n502 : __s1_row);
      __s1_p <= (fire_s12 ? n548 : __s1_p);
      __s1_hits <= (fire_s12 ? n414 : __s1_hits);
      __s2_ret <= (in_s22 ? 1'b1 : (in_s21 ? 1'b0 : (in_s15 ? 1'b0 : (in_s13 ? 1'b0 : __s2_ret))));
      __s2_hits <= (in_s20 ? n662 : __s2_hits);
    end
  end

  // cache__valid [0:15] -- distributed RAM: one sync write port, async reads
  always @(posedge clk) begin
    if (!rst_n) begin
      for (cache__valid_ix = 0; cache__valid_ix < 16; cache__valid_ix = cache__valid_ix + 1) cache__valid[cache__valid_ix] <= 4'd0;
    end else if ((fire_s12 | in_s22)) begin
      cache__valid[(in_s22 ? __s2_s_r : (fire_s12 ? __s1_s_r : 4'd0))] <= (in_s22 ? (__s2_vmask_r & (~(({{3{1'b0}}, 1'b1}) << __s2_h_way_r))) : (fire_s12 ? (__s1_vmask_r | (({{3{1'b0}}, 1'b1}) << __s1_target)) : 4'd0));
    end
  end

  // cache__entries [0:15] -- block RAM: one sync write port, sync reads
  always @(posedge clk) begin
    if (fire_s12) begin
      cache__entries[__s1_s_r] <= n502;
    end
    if (n890) cache__entries_q <= cache__entries[n891];
  end

  // cache__plru [0:15] -- distributed RAM: one sync write port, async reads
  always @(posedge clk) begin
    if (!rst_n) begin
      for (cache__plru_ix = 0; cache__plru_ix < 16; cache__plru_ix = cache__plru_ix + 1) cache__plru[cache__plru_ix] <= 3'd0;
    end else if ((in_s9 | fire_s12)) begin
      cache__plru[(fire_s12 ? __s1_s_r : (in_s9 ? __s0_s_r : 4'd0))] <= (fire_s12 ? n548 : (in_s9 ? n279 : 3'd0));
    end
  end

endmodule

module set_assoc_cache_core (
    input         clk,
    input         rst_n,
    input  [1:0]  req_wsalt,
    output [1:0]  req_rsalt,
    input  [99:0] req_data,
    output [1:0]  rsp_wsalt,
    input  [1:0]  rsp_rsalt,
    output [67:0] rsp_data
);

  SetAssocServer__u16__u32__16__4 u_SetAssocServer__u16__u32__16__4 (
    .clk       (clk),
    .rst_n     (rst_n),
    .req_wsalt (req_wsalt),
    .req_rsalt (req_rsalt),
    .req_data  (req_data),
    .rsp_wsalt (rsp_wsalt),
    .rsp_rsalt (rsp_rsalt),
    .rsp_data  (rsp_data)
  );

endmodule

module ddl_wport_to_salt_50 (
    input         clk,
    input         rst_n,
    output [1:0]  o_wsalt,
    input  [1:0]  o_rsalt,
    output [99:0] o_data,
    output        can_receive,
    input         receive_en,
    input  [49:0] data_write_in
);

  reg [49:0] o_e0;
  reg [49:0] o_e1;
  reg [1:0] o_wsalt_q;

  wire o_widx = o_wsalt_q[0] ^ o_wsalt_q[1];
  wire o_full = o_wsalt_q == (~o_rsalt);
  wire room = !o_full;
  wire push = receive_en & room;

  assign can_receive = room;
  assign o_data = {o_e1, o_e0};
  assign o_wsalt = o_wsalt_q;

  always @(posedge clk) begin
    if (!rst_n) begin
      o_e0 <= 50'd0;
      o_e1 <= 50'd0;
      o_wsalt_q <= 2'd0;
    end else begin
      o_e0 <= ((push & (!o_widx)) ? data_write_in : o_e0);
      o_e1 <= ((push & o_widx) ? data_write_in : o_e1);
      o_wsalt_q <= (push ? (o_wsalt_q ^ (o_widx ? 2'd2 : 2'd1)) : o_wsalt_q);
    end
  end

endmodule

module ddl_salt_to_rport_34 (
    input         clk,
    input         rst_n,
    input  [1:0]  i_wsalt,
    output [1:0]  i_rsalt,
    input  [67:0] i_data,
    output        has_data,
    input         drop_item,
    output [33:0] data_read_out
);

  reg [1:0] rsalt_q;

  wire i_empty = i_wsalt == rsalt_q;
  wire has_item = !i_empty;
  wire i_ridx = rsalt_q[0] ^ rsalt_q[1];
  wire [33:0] i_item = i_ridx ? i_data[67:34] : i_data[33:0];
  wire take = has_item & drop_item;

  assign data_read_out = i_item;
  assign has_data = has_item;
  assign i_rsalt = rsalt_q;

  always @(posedge clk) begin
    if (!rst_n) begin
      rsalt_q <= 2'd0;
    end else begin
      rsalt_q <= (take ? (rsalt_q ^ (i_ridx ? 2'd2 : 2'd1)) : rsalt_q);
    end
  end

endmodule

module set_assoc_cache (
    input         clk,
    input         rst_n,
    output        req_can_receive,
    input         req_receive_en,
    input  [49:0] req_data_write_in,
    output        rsp_has_data,
    input         rsp_drop_item,
    output [33:0] rsp_data_read_out
);

  wire [1:0] req_wsalt;
  wire [1:0] req_rsalt;
  wire [99:0] req_data;
  wire [1:0] rsp_wsalt;
  wire [1:0] rsp_rsalt;
  wire [67:0] rsp_data;

  ddl_wport_to_salt_50 u_req_adapt (
    .clk           (clk),
    .rst_n         (rst_n),
    .o_wsalt       (req_wsalt),
    .o_rsalt       (req_rsalt),
    .o_data        (req_data),
    .can_receive   (req_can_receive),
    .receive_en    (req_receive_en),
    .data_write_in (req_data_write_in)
  );

  ddl_salt_to_rport_34 u_rsp_adapt (
    .clk           (clk),
    .rst_n         (rst_n),
    .i_wsalt       (rsp_wsalt),
    .i_rsalt       (rsp_rsalt),
    .i_data        (rsp_data),
    .has_data      (rsp_has_data),
    .drop_item     (rsp_drop_item),
    .data_read_out (rsp_data_read_out)
  );

  set_assoc_cache_core u_set_assoc_cache_core (
    .clk       (clk),
    .rst_n     (rst_n),
    .req_wsalt (req_wsalt),
    .req_rsalt (req_rsalt),
    .req_data  (req_data),
    .rsp_wsalt (rsp_wsalt),
    .rsp_rsalt (rsp_rsalt),
    .rsp_data  (rsp_data)
  );

endmodule
