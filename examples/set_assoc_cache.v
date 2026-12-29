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

  wire [19:0] v_padded = {{4{1'b0}}, key};
  wire [19:0] w_14 = v_padded >> 1'b0;
  wire [19:0] w_20 = v_padded >> 3'd4;
  wire [19:0] w_26 = v_padded >> 4'd8;
  wire [19:0] w_32 = v_padded >> 4'hC;

  assign result = ((((4'd0 ^ (w_14[3:0])) ^ (w_20[3:0])) ^ (w_26[3:0])) ^ (w_32[3:0]));

endmodule

module TreePlru__4__touch (
    input  [2:0] self,
    output [2:0] self_out,
    input  [1:0] way
);

  wire [1:0] w_10 = way >> 1'b1;
  wire v_b = w_10[0];
  wire [2:0] v_mask = ({{2{1'b0}}, 1'b1}) << 4'd0;
  wire [2:0] w_22 = v_b ? {(self[2:0] & (~v_mask))} : {(self[2:0] | v_mask)};
  wire [1:0] w_35 = way >> 1'b0;
  wire v_b_1 = w_35[0];
  wire [2:0] v_mask_1 = ({{2{1'b0}}, 1'b1}) << (((4'd0 << 1'b1) + 4'd1) + ({{3{1'b0}}, v_b}));

  assign self_out = (v_b_1 ? {(w_22[2:0] & (~v_mask_1))} : {(w_22[2:0] | v_mask_1)});

endmodule

module TreePlru__4__victim (
    input  [2:0] self,
    output [1:0] result
);

  wire [2:0] w_10 = self[2:0] >> 4'd0;
  wire v_dir = w_10[0];
  wire [2:0] w_25 = self[2:0] >> (((4'd0 << 1'b1) + 4'd1) + ({{3{1'b0}}, v_dir}));
  wire v_dir_1 = w_25[0];

  assign result = ((((2'd0 << 1'b1) | ({{1{1'b0}}, v_dir})) << 1'b1) | ({{1{1'b0}}, v_dir_1}));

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

  reg [4:0] v_state;
  reg [1:0] v_req_rsalt_q;
  reg [33:0] v_rsp_e0;
  reg [33:0] v_rsp_e1;
  reg [1:0] v_rsp_wsalt_q;
  reg v_rd_valid_s7;
  reg v_rd_valid_s11;
  reg v_rd_valid_s19;
  reg [15:0] v__local0_k_r;
  reg [47:0] v_e_r;
  reg [15:0] v_k_r;
  reg [15:0] v___s0_key_r;
  reg [3:0] v___s0_s_r;
  reg [3:0] v___s0_vmask_r;
  reg [31:0] v_v_r;
  reg [191:0] v___s0_row_r;
  reg [1:0] v___s0_way_r;
  reg [15:0] v___s1_key_r;
  reg [191:0] v___s1_row_init_r;
  reg [3:0] v___s1_s_r;
  reg [31:0] v___s1_val_r;
  reg [3:0] v___s1_vmask_r;
  reg [15:0] v___s2_key_r;
  reg [3:0] v___s2_s_r;
  reg [3:0] v___s2_vmask_r;
  reg [191:0] v___s2_row_r;
  reg [1:0] v___s2_h_way_r;
  reg [32:0] v___s0_ret;
  reg [3:0] v___s0_hits;
  reg [127:0] v___s0_vals;
  reg [2:0] v___s0_p;
  reg [191:0] v___s1_row;
  reg [2:0] v___s1_p;
  reg [3:0] v___s1_hits;
  reg v___s2_ret;
  reg [3:0] v___s2_hits;

  reg [3:0] v_cache__valid [0:15];
  integer v_cache__valid_ix;
  reg [191:0] v_cache__entries [0:15];
  reg [191:0] v_cache__entries_q;
  reg [2:0] v_cache__plru [0:15];
  integer v_cache__plru_ix;

  wire v_req_empty = req_wsalt == v_req_rsalt_q;
  wire v_req_ridx = v_req_rsalt_q[0] ^ v_req_rsalt_q[1];
  wire [49:0] v_req_item = v_req_ridx ? req_data[99:50] : req_data[49:0];
  wire v_rsp_full = v_rsp_wsalt_q == (~rsp_rsalt);
  wire w_29 = !v_rsp_full;
  wire v_rsp_widx = v_rsp_wsalt_q[0] ^ v_rsp_wsalt_q[1];
  wire v_in_s0 = v_state == 5'd0;
  wire v_in_s1 = v_state == 5'd1;
  wire v_in_s2 = v_state == 5'd2;
  wire v_in_s3 = v_state == 5'd3;
  wire v_in_s4 = v_state == 5'd4;
  wire v_in_s5 = v_state == 5'd5;
  wire v_in_s6 = v_state == 5'd6;
  wire v_in_s7 = v_state == 5'd7;
  wire v_in_s8 = v_state == 5'd8;
  wire v_in_s9 = v_state == 5'd9;
  wire v_in_s10 = v_state == 5'hA;
  wire v_in_s11 = v_state == 5'hB;
  wire v_in_s12 = v_state == 5'hC;
  wire v_in_s13 = v_state == 5'hD;
  wire v_in_s14 = v_state == 5'hE;
  wire v_in_s15 = v_state == 5'hF;
  wire v_in_s16 = v_state == 5'h10;
  wire v_in_s17 = v_state == 5'h11;
  wire v_in_s18 = v_state == 5'h12;
  wire v_in_s19 = v_state == 5'h13;
  wire v_in_s20 = v_state == 5'h14;
  wire v_in_s21 = v_state == 5'h15;
  wire v_in_s22 = v_state == 5'h16;
  wire v_in_s23 = v_state == 5'h17;
  wire v_fire_s0 = v_in_s0 & (!v_req_empty);
  wire v_fire_s5 = v_in_s5 & w_29;
  wire v_fire_s6 = v_in_s6 & w_29;
  wire v_fire_s12 = v_in_s12 & w_29;
  wire v_fire_s17 = v_in_s17 & w_29;
  wire v_fire_s18 = v_in_s18 & w_29;
  wire v_fire_s23 = v_in_s23 & w_29;
  wire [1:0] v_sel_s0 = v_req_item[49:48];
  wire [15:0] v_k = v_req_item[47:32];
  wire [15:0] v__local0_k = v_req_item[47:32];
  wire [19:0] v_padded = {{4{1'b0}}, v___s0_key_r};
  wire [19:0] w_118 = v_padded >> 1'b0;
  wire [19:0] w_124 = v_padded >> 3'd4;
  wire [19:0] w_130 = v_padded >> 4'd8;
  wire [19:0] w_136 = v_padded >> 4'hC;
  wire [3:0] v___s0_s = (((4'd0 ^ (w_118[3:0])) ^ (w_124[3:0])) ^ (w_130[3:0])) ^ (w_136[3:0]);
  wire [3:0] v___s0_vmask = v_cache__valid[v___s0_s];
  wire v_branch_s2 = v___s0_vmask == 4'd0;
  wire [191:0] w_149 = v_cache__entries_q;
  wire [191:0] v___s0_row_live = v_rd_valid_s7 ? w_149 : v___s0_row_r;
  wire [3:0] v___s0_hits_1 = 4'd0;
  wire [127:0] v___s0_vals_1 = 128'd0;
  wire [3:0] w_158 = v___s0_vmask_r >> 1'b0;
  wire [47:0] w_160 = v___s0_row_live[47:0];
  wire [3:0] w_165 = {v___s0_hits_1[3:1], ((w_158[0]) & (w_160[47:32] == v___s0_key_r))};
  wire [47:0] w_166 = v___s0_row_live[47:0];
  wire [127:0] w_169 = {v___s0_vals_1[127:32], w_166[31:0]};
  wire [3:0] w_171 = v___s0_vmask_r >> 1'b1;
  wire [47:0] w_173 = v___s0_row_live[95:48];
  wire [3:0] w_179 = {w_165[3:2], ((w_171[0]) & (w_173[47:32] == v___s0_key_r)), w_165[0]};
  wire [47:0] w_180 = v___s0_row_live[95:48];
  wire [127:0] w_184 = {w_169[127:64], w_180[31:0], w_169[31:0]};
  wire [3:0] w_186 = v___s0_vmask_r >> 2'd2;
  wire [47:0] w_188 = v___s0_row_live[143:96];
  wire [3:0] w_194 = {w_179[3], ((w_186[0]) & (w_188[47:32] == v___s0_key_r)), w_179[1:0]};
  wire [47:0] w_195 = v___s0_row_live[143:96];
  wire [127:0] w_199 = {w_184[127:96], w_195[31:0], w_184[63:0]};
  wire [3:0] w_201 = v___s0_vmask_r >> 2'd3;
  wire [47:0] w_203 = v___s0_row_live[191:144];
  wire [3:0] w_208 = {((w_201[0]) & (w_203[47:32] == v___s0_key_r)), w_194[2:0]};
  wire [47:0] w_209 = v___s0_row_live[191:144];
  wire w_213 = w_208[0];
  wire w_214 = w_208[1];
  wire w_215 = w_208[2];
  wire w_216 = w_208[3];
  wire w_217 = w_213 | w_214;
  wire w_220 = w_215 | w_216;
  wire v_branch_s8 = w_217 | w_220;
  wire [1:0] v___s0_way = {((!w_217) & w_220), (w_217 ? ((!w_213) & w_214) : ((!w_215) & w_216))};
  wire [2:0] v___s0_p_1 = v_cache__plru[v___s0_s_r];
  wire [1:0] w_242 = v___s0_way_r >> 1'b1;
  wire v_b = w_242[0];
  wire [2:0] v_mask = ({{2{1'b0}}, 1'b1}) << 4'd0;
  wire [2:0] w_254 = v_b ? {(v___s0_p_1[2:0] & (~v_mask))} : {(v___s0_p_1[2:0] | v_mask)};
  wire [1:0] w_267 = v___s0_way_r >> 1'b0;
  wire v_b_1 = w_267[0];
  wire [2:0] v_mask_1 = ({{2{1'b0}}, 1'b1}) << (((4'd0 << 1'b1) + 4'd1) + ({{3{1'b0}}, v_b}));
  wire [2:0] w_279 = v_b_1 ? {(w_254[2:0] & (~v_mask_1))} : {(w_254[2:0] | v_mask_1)};
  wire v_sel_s4 = v___s0_ret[32];
  wire [31:0] v_v = v___s0_ret[31:0];
  wire [15:0] v___s1_key = v_e_r[47:32];
  wire [31:0] v___s1_val = v_e_r[31:0];
  wire [19:0] v_padded_1 = {{4{1'b0}}, v___s1_key};
  wire [19:0] w_343 = v_padded_1 >> 1'b0;
  wire [19:0] w_349 = v_padded_1 >> 3'd4;
  wire [19:0] w_355 = v_padded_1 >> 4'd8;
  wire [19:0] w_361 = v_padded_1 >> 4'hC;
  wire [3:0] v___s1_s = (((4'd0 ^ (w_343[3:0])) ^ (w_349[3:0])) ^ (w_355[3:0])) ^ (w_361[3:0]);
  wire [3:0] v___s1_vmask = v_cache__valid[v___s1_s];
  wire [191:0] w_365 = v_cache__entries_q;
  wire [191:0] v___s1_row_init_live = v_rd_valid_s11 ? w_365 : v___s1_row_init_r;
  wire [2:0] v___s1_p_1 = v_cache__plru[v___s1_s_r];
  wire [3:0] v___s1_hits_1 = 4'd0;
  wire [3:0] w_378 = v___s1_vmask_r >> 1'b0;
  wire [47:0] w_380 = v___s1_row_init_live[47:0];
  wire [3:0] w_385 = {v___s1_hits_1[3:1], ((w_378[0]) & (w_380[47:32] == v___s1_key_r))};
  wire [3:0] w_387 = v___s1_vmask_r >> 1'b1;
  wire [47:0] w_389 = v___s1_row_init_live[95:48];
  wire [3:0] w_395 = {w_385[3:2], ((w_387[0]) & (w_389[47:32] == v___s1_key_r)), w_385[0]};
  wire [3:0] w_397 = v___s1_vmask_r >> 2'd2;
  wire [47:0] w_399 = v___s1_row_init_live[143:96];
  wire [3:0] w_405 = {w_395[3], ((w_397[0]) & (w_399[47:32] == v___s1_key_r)), w_395[1:0]};
  wire [3:0] w_407 = v___s1_vmask_r >> 2'd3;
  wire [47:0] w_409 = v___s1_row_init_live[191:144];
  wire [3:0] w_414 = {((w_407[0]) & (w_409[47:32] == v___s1_key_r)), w_405[2:0]};
  wire w_415 = w_414[0];
  wire w_416 = w_414[1];
  wire w_417 = w_414[2];
  wire w_418 = w_414[3];
  wire w_419 = w_415 | w_416;
  wire w_422 = w_417 | w_418;
  wire v___s1_found = w_419 | w_422;
  wire [1:0] v___s1_h_way = {((!w_419) & w_422), (w_419 ? ((!w_415) & w_416) : ((!w_417) & w_418))};
  wire [3:0] w_430 = ~v___s1_vmask_r;
  wire w_431 = w_430[0];
  wire w_432 = w_430[1];
  wire w_433 = w_430[2];
  wire w_434 = w_430[3];
  wire w_435 = w_431 | w_432;
  wire w_438 = w_433 | w_434;
  wire v___s1_has_empty = w_435 | w_438;
  wire [1:0] v___s1_e_way = {((!w_435) & w_438), (w_435 ? ((!w_431) & w_432) : ((!w_433) & w_434))};
  wire [2:0] w_455 = v___s1_p_1[2:0] >> 4'd0;
  wire v_dir = w_455[0];
  wire [2:0] w_470 = v___s1_p_1[2:0] >> (((4'd0 << 1'b1) + 4'd1) + ({{3{1'b0}}, v_dir}));
  wire v_dir_1 = w_470[0];
  wire [1:0] v___s1_target = v___s1_found ? v___s1_h_way : (v___s1_has_empty ? v___s1_e_way : ((((2'd0 << 1'b1) | ({{1{1'b0}}, v_dir})) << 1'b1) | ({{1{1'b0}}, v_dir_1})));
  wire [47:0] w_485 = {v___s1_key_r, v___s1_val_r};
  wire [191:0] w_502 = {((v___s1_target == 2'd3) ? w_485 : v___s1_row_init_live[191:144]), ((v___s1_target == 2'd2) ? w_485 : v___s1_row_init_live[143:96]), ((v___s1_target == 2'd1) ? w_485 : v___s1_row_init_live[95:48]), ((v___s1_target == 2'd0) ? w_485 : v___s1_row_init_live[47:0])};
  wire [1:0] w_511 = v___s1_target >> 1'b1;
  wire v_b_2 = w_511[0];
  wire [2:0] v_mask_2 = ({{2{1'b0}}, 1'b1}) << 4'd0;
  wire [2:0] w_523 = v_b_2 ? {(v___s1_p_1[2:0] & (~v_mask_2))} : {(v___s1_p_1[2:0] | v_mask_2)};
  wire [1:0] w_536 = v___s1_target >> 1'b0;
  wire v_b_3 = w_536[0];
  wire [2:0] v_mask_3 = ({{2{1'b0}}, 1'b1}) << (((4'd0 << 1'b1) + 4'd1) + ({{3{1'b0}}, v_b_2}));
  wire [2:0] w_548 = v_b_3 ? {(w_523[2:0] & (~v_mask_3))} : {(w_523[2:0] | v_mask_3)};
  wire [19:0] v_padded_2 = {{4{1'b0}}, v___s2_key_r};
  wire [19:0] w_587 = v_padded_2 >> 1'b0;
  wire [19:0] w_593 = v_padded_2 >> 3'd4;
  wire [19:0] w_599 = v_padded_2 >> 4'd8;
  wire [19:0] w_605 = v_padded_2 >> 4'hC;
  wire [3:0] v___s2_s = (((4'd0 ^ (w_587[3:0])) ^ (w_593[3:0])) ^ (w_599[3:0])) ^ (w_605[3:0]);
  wire [3:0] v___s2_vmask = v_cache__valid[v___s2_s];
  wire v_branch_s14 = v___s2_vmask == 4'd0;
  wire [191:0] w_618 = v_cache__entries_q;
  wire [191:0] v___s2_row_live = v_rd_valid_s19 ? w_618 : v___s2_row_r;
  wire [3:0] v___s2_hits_1 = 4'd0;
  wire [3:0] w_626 = v___s2_vmask_r >> 1'b0;
  wire [47:0] w_628 = v___s2_row_live[47:0];
  wire [3:0] w_633 = {v___s2_hits_1[3:1], ((w_626[0]) & (w_628[47:32] == v___s2_key_r))};
  wire [3:0] w_635 = v___s2_vmask_r >> 1'b1;
  wire [47:0] w_637 = v___s2_row_live[95:48];
  wire [3:0] w_643 = {w_633[3:2], ((w_635[0]) & (w_637[47:32] == v___s2_key_r)), w_633[0]};
  wire [3:0] w_645 = v___s2_vmask_r >> 2'd2;
  wire [47:0] w_647 = v___s2_row_live[143:96];
  wire [3:0] w_653 = {w_643[3], ((w_645[0]) & (w_647[47:32] == v___s2_key_r)), w_643[1:0]};
  wire [3:0] w_655 = v___s2_vmask_r >> 2'd3;
  wire [47:0] w_657 = v___s2_row_live[191:144];
  wire [3:0] w_662 = {((w_655[0]) & (w_657[47:32] == v___s2_key_r)), w_653[2:0]};
  wire w_663 = w_662[0];
  wire w_664 = w_662[1];
  wire w_665 = w_662[2];
  wire w_666 = w_662[3];
  wire w_667 = w_663 | w_664;
  wire w_670 = w_665 | w_666;
  wire v___s2_found = w_667 | w_670;
  wire [1:0] v___s2_h_way = {((!w_667) & w_670), (w_667 ? ((!w_663) & w_664) : ((!w_665) & w_666))};
  wire v_branch_s20 = !v___s2_found;
  wire v_rsp_take = ((((v_fire_s5 | v_fire_s6) | v_fire_s12) | v_fire_s17) | v_fire_s18) | v_fire_s23;
  wire [33:0] w_725 = v_in_s23 ? 34'h200000000 : (v_in_s18 ? 34'h100000000 : (v_in_s17 ? 34'h200000000 : (v_in_s12 ? 34'h200000000 : (v_in_s6 ? 34'h100000000 : {2'd0, v_v_r}))));
  reg [4:0] w_795;
  reg [4:0] w_809;
  wire w_890 = (v_in_s7 | v_in_s11) | v_in_s19;
  wire [3:0] w_891 = v_in_s19 ? v___s2_s_r : (v_in_s11 ? v___s1_s : v___s0_s_r);

  always @* begin
    case (v_sel_s4)
      1'b1: w_795 = 5'd5;
      default: w_795 = 5'd6;
    endcase
  end

  always @* begin
    case (v_sel_s0)
      2'd0: w_809 = 5'd1;
      2'd1: w_809 = 5'hB;
      2'd2: w_809 = 5'hD;
      default: w_809 = 5'h17;
    endcase
  end

  assign req_rsalt = v_req_rsalt_q;
  assign rsp_wsalt = v_rsp_wsalt_q;
  assign rsp_data = {v_rsp_e1, v_rsp_e0};

  always @(posedge clk) begin
    if (!rst_n) begin
      v_state <= 5'd0;
      v_req_rsalt_q <= 2'd0;
      v_rsp_e0 <= 34'd0;
      v_rsp_e1 <= 34'd0;
      v_rsp_wsalt_q <= 2'd0;
      v_rd_valid_s7 <= 1'b0;
      v_rd_valid_s11 <= 1'b0;
      v_rd_valid_s19 <= 1'b0;
      v__local0_k_r <= 16'd0;
      v_e_r <= 48'd0;
      v_k_r <= 16'd0;
      v___s0_key_r <= 16'd0;
      v___s0_s_r <= 4'd0;
      v___s0_vmask_r <= 4'd0;
      v_v_r <= 32'd0;
      v___s0_row_r <= 192'd0;
      v___s0_way_r <= 2'd0;
      v___s1_key_r <= 16'd0;
      v___s1_row_init_r <= 192'd0;
      v___s1_s_r <= 4'd0;
      v___s1_val_r <= 32'd0;
      v___s1_vmask_r <= 4'd0;
      v___s2_key_r <= 16'd0;
      v___s2_s_r <= 4'd0;
      v___s2_vmask_r <= 4'd0;
      v___s2_row_r <= 192'd0;
      v___s2_h_way_r <= 2'd0;
      v___s0_ret <= 33'd0;
      v___s0_hits <= 4'd0;
      v___s0_vals <= 128'd0;
      v___s0_p <= 3'd0;
      v___s1_row <= 192'd0;
      v___s1_p <= 3'd0;
      v___s1_hits <= 4'd0;
      v___s2_ret <= 1'b0;
      v___s2_hits <= 4'd0;
    end else begin
      v_state <= ((((((((((((((((((((((((v_fire_s0 | v_in_s1) | v_in_s2) | v_in_s3) | v_in_s4) | v_fire_s5) | v_fire_s6) | v_in_s7) | v_in_s8) | v_in_s9) | v_in_s10) | v_in_s11) | v_fire_s12) | v_in_s13) | v_in_s14) | v_in_s15) | v_in_s16) | v_fire_s17) | v_fire_s18) | v_in_s19) | v_in_s20) | v_in_s21) | v_in_s22) | v_fire_s23) ? (v_fire_s0 ? w_809 : (v_in_s1 ? 5'd2 : (v_in_s2 ? (v_branch_s2 ? 5'd3 : 5'd7) : (v_in_s3 ? 5'd4 : (v_in_s4 ? w_795 : (v_fire_s5 ? 5'd0 : (v_fire_s6 ? 5'd0 : (v_in_s7 ? 5'd8 : (v_in_s8 ? (v_branch_s8 ? 5'd9 : 5'hA) : (v_in_s9 ? 5'd4 : (v_in_s10 ? 5'd4 : (v_in_s11 ? 5'hC : (v_fire_s12 ? 5'd0 : (v_in_s13 ? 5'hE : (v_in_s14 ? (v_branch_s14 ? 5'hF : 5'h13) : (v_in_s15 ? 5'h10 : (v_in_s16 ? (v___s2_ret ? 5'h11 : 5'h12) : (v_fire_s17 ? 5'd0 : (v_fire_s18 ? 5'd0 : (v_in_s19 ? 5'h14 : (v_in_s20 ? (v_branch_s20 ? 5'h15 : 5'h16) : (v_in_s21 ? 5'h10 : (v_in_s22 ? 5'h10 : (v_fire_s23 ? 5'd0 : 5'd0)))))))))))))))))))))))) : v_state);
      v_req_rsalt_q <= (v_fire_s0 ? (v_req_rsalt_q ^ (v_req_ridx ? 2'd2 : 2'd1)) : v_req_rsalt_q);
      v_rsp_e0 <= ((v_rsp_take & (!v_rsp_widx)) ? w_725 : v_rsp_e0);
      v_rsp_e1 <= ((v_rsp_take & v_rsp_widx) ? w_725 : v_rsp_e1);
      v_rsp_wsalt_q <= (v_rsp_take ? (v_rsp_wsalt_q ^ (v_rsp_widx ? 2'd2 : 2'd1)) : v_rsp_wsalt_q);
      v_rd_valid_s7 <= v_in_s7;
      v_rd_valid_s11 <= v_in_s11;
      v_rd_valid_s19 <= v_in_s19;
      v__local0_k_r <= (v_fire_s0 ? v__local0_k : v__local0_k_r);
      v_e_r <= (v_fire_s0 ? v_req_item[47:0] : v_e_r);
      v_k_r <= (v_fire_s0 ? v_k : v_k_r);
      v___s0_key_r <= (v_in_s1 ? v_k_r : v___s0_key_r);
      v___s0_s_r <= (v_in_s2 ? v___s0_s : v___s0_s_r);
      v___s0_vmask_r <= (v_in_s2 ? v___s0_vmask : v___s0_vmask_r);
      v_v_r <= (v_in_s4 ? v_v : v_v_r);
      v___s0_row_r <= (v_rd_valid_s7 ? w_149 : v___s0_row_r);
      v___s0_way_r <= (v_in_s8 ? v___s0_way : v___s0_way_r);
      v___s1_key_r <= (v_in_s11 ? v___s1_key : v___s1_key_r);
      v___s1_row_init_r <= (v_rd_valid_s11 ? w_365 : v___s1_row_init_r);
      v___s1_s_r <= (v_in_s11 ? v___s1_s : v___s1_s_r);
      v___s1_val_r <= (v_in_s11 ? v___s1_val : v___s1_val_r);
      v___s1_vmask_r <= (v_in_s11 ? v___s1_vmask : v___s1_vmask_r);
      v___s2_key_r <= (v_in_s13 ? v__local0_k_r : v___s2_key_r);
      v___s2_s_r <= (v_in_s14 ? v___s2_s : v___s2_s_r);
      v___s2_vmask_r <= (v_in_s14 ? v___s2_vmask : v___s2_vmask_r);
      v___s2_row_r <= (v_rd_valid_s19 ? w_618 : v___s2_row_r);
      v___s2_h_way_r <= (v_in_s20 ? v___s2_h_way : v___s2_h_way_r);
      v___s0_ret <= (v_in_s10 ? 33'd0 : (v_in_s9 ? {1'b1, (((v___s0_hits[0] ? v___s0_vals[31:0] : 32'd0) | (v___s0_hits[1] ? v___s0_vals[63:32] : 32'd0)) | ((v___s0_hits[2] ? v___s0_vals[95:64] : 32'd0) | (v___s0_hits[3] ? v___s0_vals[127:96] : 32'd0)))} : (v_in_s3 ? 33'd0 : (v_in_s1 ? 33'd0 : v___s0_ret))));
      v___s0_hits <= (v_in_s8 ? w_208 : v___s0_hits);
      v___s0_vals <= (v_in_s8 ? {w_209[31:0], w_199[95:0]} : v___s0_vals);
      v___s0_p <= (v_in_s9 ? w_279 : v___s0_p);
      v___s1_row <= (v_fire_s12 ? w_502 : v___s1_row);
      v___s1_p <= (v_fire_s12 ? w_548 : v___s1_p);
      v___s1_hits <= (v_fire_s12 ? w_414 : v___s1_hits);
      v___s2_ret <= (v_in_s22 ? 1'b1 : (v_in_s21 ? 1'b0 : (v_in_s15 ? 1'b0 : (v_in_s13 ? 1'b0 : v___s2_ret))));
      v___s2_hits <= (v_in_s20 ? w_662 : v___s2_hits);
    end
  end

  // v_cache__valid [0:15] -- distributed RAM: one sync write port, async reads
  always @(posedge clk) begin
    if (!rst_n) begin
      for (v_cache__valid_ix = 0; v_cache__valid_ix < 16; v_cache__valid_ix = v_cache__valid_ix + 1) v_cache__valid[v_cache__valid_ix] <= 4'd0;
    end else if ((v_fire_s12 | v_in_s22)) begin
      v_cache__valid[(v_in_s22 ? v___s2_s_r : (v_fire_s12 ? v___s1_s_r : 4'd0))] <= (v_in_s22 ? (v___s2_vmask_r & (~(({{3{1'b0}}, 1'b1}) << v___s2_h_way_r))) : (v_fire_s12 ? (v___s1_vmask_r | (({{3{1'b0}}, 1'b1}) << v___s1_target)) : 4'd0));
    end
  end

  // v_cache__entries [0:15] -- block RAM: one sync write port, sync reads
  always @(posedge clk) begin
    if (v_fire_s12) begin
      v_cache__entries[v___s1_s_r] <= w_502;
    end
    if (w_890) v_cache__entries_q <= v_cache__entries[w_891];
  end

  // v_cache__plru [0:15] -- distributed RAM: one sync write port, async reads
  always @(posedge clk) begin
    if (!rst_n) begin
      for (v_cache__plru_ix = 0; v_cache__plru_ix < 16; v_cache__plru_ix = v_cache__plru_ix + 1) v_cache__plru[v_cache__plru_ix] <= 3'd0;
    end else if ((v_in_s9 | v_fire_s12)) begin
      v_cache__plru[(v_fire_s12 ? v___s1_s_r : (v_in_s9 ? v___s0_s_r : 4'd0))] <= (v_fire_s12 ? w_548 : (v_in_s9 ? w_279 : 3'd0));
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

  reg [49:0] v_o_e0;
  reg [49:0] v_o_e1;
  reg [1:0] v_o_wsalt_q;

  wire v_o_widx = v_o_wsalt_q[0] ^ v_o_wsalt_q[1];
  wire v_o_full = v_o_wsalt_q == (~o_rsalt);
  wire v_room = !v_o_full;
  wire v_push = receive_en & v_room;

  assign can_receive = v_room;
  assign o_data = {v_o_e1, v_o_e0};
  assign o_wsalt = v_o_wsalt_q;

  always @(posedge clk) begin
    if (!rst_n) begin
      v_o_e0 <= 50'd0;
      v_o_e1 <= 50'd0;
      v_o_wsalt_q <= 2'd0;
    end else begin
      v_o_e0 <= ((v_push & (!v_o_widx)) ? data_write_in : v_o_e0);
      v_o_e1 <= ((v_push & v_o_widx) ? data_write_in : v_o_e1);
      v_o_wsalt_q <= (v_push ? (v_o_wsalt_q ^ (v_o_widx ? 2'd2 : 2'd1)) : v_o_wsalt_q);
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

  reg [1:0] v_rsalt_q;

  wire v_i_empty = i_wsalt == v_rsalt_q;
  wire v_has_item = !v_i_empty;
  wire v_i_ridx = v_rsalt_q[0] ^ v_rsalt_q[1];
  wire [33:0] v_i_item = v_i_ridx ? i_data[67:34] : i_data[33:0];
  wire v_take = v_has_item & drop_item;

  assign data_read_out = v_i_item;
  assign has_data = v_has_item;
  assign i_rsalt = v_rsalt_q;

  always @(posedge clk) begin
    if (!rst_n) begin
      v_rsalt_q <= 2'd0;
    end else begin
      v_rsalt_q <= (v_take ? (v_rsalt_q ^ (v_i_ridx ? 2'd2 : 2'd1)) : v_rsalt_q);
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
