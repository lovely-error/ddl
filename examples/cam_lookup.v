// GENERATED FILE -- DO NOT EDIT BY HAND
//
// Regenerate with: ddl build examples/cam_lookup.ddl -o examples/cam_lookup.v
//
// Verilog-2005. No `$clog2`, no width casts in expressions and no
// function calls: all three make GowinSynthesis exit with an empty log.

module CamServer__u16__u32__8 (
    input         clk,
    input         rst_n,
    input  [1:0]  req_wsalt,
    output [1:0]  req_rsalt,
    input  [99:0] req_data,
    output [1:0]  rsp_wsalt,
    input  [1:0]  rsp_rsalt,
    output [67:0] rsp_data
);

  reg [7:0] v_table__valid;
  reg [127:0] v_table__keys;
  reg [255:0] v_table__vals;
  reg [3:0] v_state;
  reg [1:0] v_req_rsalt_q;
  reg [33:0] v_rsp_e0;
  reg [33:0] v_rsp_e1;
  reg [1:0] v_rsp_wsalt_q;
  reg [15:0] v__local0_k_r;
  reg [47:0] v_e_r;
  reg [15:0] v_k_r;
  reg [31:0] v_v_r;
  reg v___s1_done;
  reg [32:0] v___s1_ret;
  reg [7:0] v___s1_hits;
  reg v___s2_done;
  reg v___s2_ret;
  reg [7:0] v___s2_hits;
  reg v___s3_done;
  reg v___s3_ret;
  reg [7:0] v___s3_hits;

  wire v_req_empty = req_wsalt == v_req_rsalt_q;
  wire v_req_ridx = v_req_rsalt_q[0] ^ v_req_rsalt_q[1];
  wire [49:0] v_req_item = v_req_ridx ? req_data[99:50] : req_data[49:0];
  wire v_rsp_full = v_rsp_wsalt_q == (~rsp_rsalt);
  wire w_24 = !v_rsp_full;
  wire v_rsp_widx = v_rsp_wsalt_q[0] ^ v_rsp_wsalt_q[1];
  wire v_in_s0 = v_state == 4'd0;
  wire v_in_s1 = v_state == 4'd1;
  wire v_in_s2 = v_state == 4'd2;
  wire v_in_s3 = v_state == 4'd3;
  wire v_in_s4 = v_state == 4'd4;
  wire v_in_s5 = v_state == 4'd5;
  wire v_in_s6 = v_state == 4'd6;
  wire v_in_s7 = v_state == 4'd7;
  wire v_in_s8 = v_state == 4'd8;
  wire v_in_s9 = v_state == 4'd9;
  wire v_in_s10 = v_state == 4'hA;
  wire v_fire_s0 = v_in_s0 & (!v_req_empty);
  wire v_fire_s2 = v_in_s2 & w_24;
  wire v_fire_s3 = v_in_s3 & w_24;
  wire v_fire_s5 = v_in_s5 & w_24;
  wire v_fire_s6 = v_in_s6 & w_24;
  wire v_fire_s8 = v_in_s8 & w_24;
  wire v_fire_s9 = v_in_s9 & w_24;
  wire v_fire_s10 = v_in_s10 & w_24;
  wire [1:0] v_sel_s0 = v_req_item[49:48];
  wire [15:0] v_k = v_req_item[47:32];
  wire [15:0] v__local0_k = v_req_item[47:32];
  wire [7:0] v___s1_hits_1 = 8'd0;
  wire [7:0] w_74 = v_table__valid >> 1'b0;
  wire [7:0] w_80 = {v___s1_hits_1[7:1], ((w_74[0]) & (v_table__keys[15:0] == v_k_r))};
  wire [7:0] w_82 = v_table__valid >> 1'b1;
  wire [7:0] w_89 = {w_80[7:2], ((w_82[0]) & (v_table__keys[31:16] == v_k_r)), w_80[0]};
  wire [7:0] w_91 = v_table__valid >> 2'd2;
  wire [7:0] w_98 = {w_89[7:3], ((w_91[0]) & (v_table__keys[47:32] == v_k_r)), w_89[1:0]};
  wire [7:0] w_100 = v_table__valid >> 2'd3;
  wire [7:0] w_107 = {w_98[7:4], ((w_100[0]) & (v_table__keys[63:48] == v_k_r)), w_98[2:0]};
  wire [7:0] w_109 = v_table__valid >> 3'd4;
  wire [7:0] w_116 = {w_107[7:5], ((w_109[0]) & (v_table__keys[79:64] == v_k_r)), w_107[3:0]};
  wire [7:0] w_118 = v_table__valid >> 3'd5;
  wire [7:0] w_125 = {w_116[7:6], ((w_118[0]) & (v_table__keys[95:80] == v_k_r)), w_116[4:0]};
  wire [7:0] w_127 = v_table__valid >> 3'd6;
  wire [7:0] w_134 = {w_125[7], ((w_127[0]) & (v_table__keys[111:96] == v_k_r)), w_125[5:0]};
  wire [7:0] w_136 = v_table__valid >> 3'd7;
  wire [7:0] w_142 = {((w_136[0]) & (v_table__keys[127:112] == v_k_r)), w_134[6:0]};
  wire v___s1_found = ((w_142[0] | w_142[1]) | (w_142[2] | w_142[3])) | ((w_142[4] | w_142[5]) | (w_142[6] | w_142[7]));
  wire w_216 = !v___s1_found;
  wire [32:0] v___st_expr_0 = w_216 ? 33'd0 : (v___s1_found ? {1'b1, ((((w_142[0] ? v_table__vals[31:0] : 32'd0) | (w_142[1] ? v_table__vals[63:32] : 32'd0)) | ((w_142[2] ? v_table__vals[95:64] : 32'd0) | (w_142[3] ? v_table__vals[127:96] : 32'd0))) | (((w_142[4] ? v_table__vals[159:128] : 32'd0) | (w_142[5] ? v_table__vals[191:160] : 32'd0)) | ((w_142[6] ? v_table__vals[223:192] : 32'd0) | (w_142[7] ? v_table__vals[255:224] : 32'd0))))} : 33'd0);
  wire v_sel_s1 = v___st_expr_0[32];
  wire [31:0] v_v = v___st_expr_0[31:0];
  wire [15:0] v___s2_key = v_e_r[47:32];
  wire [31:0] v___s2_val = v_e_r[31:0];
  wire [7:0] v___s2_hits_1 = 8'd0;
  wire [7:0] w_244 = v_table__valid >> 1'b0;
  wire [7:0] w_250 = {v___s2_hits_1[7:1], ((w_244[0]) & (v_table__keys[15:0] == v___s2_key))};
  wire [7:0] w_252 = v_table__valid >> 1'b1;
  wire [7:0] w_259 = {w_250[7:2], ((w_252[0]) & (v_table__keys[31:16] == v___s2_key)), w_250[0]};
  wire [7:0] w_261 = v_table__valid >> 2'd2;
  wire [7:0] w_268 = {w_259[7:3], ((w_261[0]) & (v_table__keys[47:32] == v___s2_key)), w_259[1:0]};
  wire [7:0] w_270 = v_table__valid >> 2'd3;
  wire [7:0] w_277 = {w_268[7:4], ((w_270[0]) & (v_table__keys[63:48] == v___s2_key)), w_268[2:0]};
  wire [7:0] w_279 = v_table__valid >> 3'd4;
  wire [7:0] w_286 = {w_277[7:5], ((w_279[0]) & (v_table__keys[79:64] == v___s2_key)), w_277[3:0]};
  wire [7:0] w_288 = v_table__valid >> 3'd5;
  wire [7:0] w_295 = {w_286[7:6], ((w_288[0]) & (v_table__keys[95:80] == v___s2_key)), w_286[4:0]};
  wire [7:0] w_297 = v_table__valid >> 3'd6;
  wire [7:0] w_304 = {w_295[7], ((w_297[0]) & (v_table__keys[111:96] == v___s2_key)), w_295[5:0]};
  wire [7:0] w_306 = v_table__valid >> 3'd7;
  wire [7:0] w_312 = {((w_306[0]) & (v_table__keys[127:112] == v___s2_key)), w_304[6:0]};
  wire w_313 = w_312[0];
  wire w_314 = w_312[1];
  wire w_315 = w_312[2];
  wire w_316 = w_312[3];
  wire w_317 = w_312[4];
  wire w_318 = w_312[5];
  wire w_319 = w_312[6];
  wire w_320 = w_312[7];
  wire w_321 = w_313 | w_314;
  wire w_324 = w_315 | w_316;
  wire w_327 = w_321 | w_324;
  wire w_332 = w_317 | w_318;
  wire w_335 = w_319 | w_320;
  wire w_338 = w_332 | w_335;
  wire v___s2_found = w_327 | w_338;
  wire [2:0] v___s2_h_idx = {((!w_327) & w_338), (w_327 ? {((!w_321) & w_324), (w_321 ? ((!w_313) & w_314) : ((!w_315) & w_316))} : {((!w_332) & w_335), (w_332 ? ((!w_317) & w_318) : ((!w_319) & w_320))})};
  wire [255:0] w_383 = v___s2_found ? {((v___s2_h_idx == 3'd7) ? v___s2_val : v_table__vals[255:224]), ((v___s2_h_idx == 3'd6) ? v___s2_val : v_table__vals[223:192]), ((v___s2_h_idx == 3'd5) ? v___s2_val : v_table__vals[191:160]), ((v___s2_h_idx == 3'd4) ? v___s2_val : v_table__vals[159:128]), ((v___s2_h_idx == 3'd3) ? v___s2_val : v_table__vals[127:96]), ((v___s2_h_idx == 3'd2) ? v___s2_val : v_table__vals[95:64]), ((v___s2_h_idx == 3'd1) ? v___s2_val : v_table__vals[63:32]), ((v___s2_h_idx == 3'd0) ? v___s2_val : v_table__vals[31:0])} : v_table__vals;
  wire w_384 = !v___s2_found;
  wire [7:0] w_385 = ~v_table__valid;
  wire w_386 = w_385[0];
  wire w_387 = w_385[1];
  wire w_388 = w_385[2];
  wire w_389 = w_385[3];
  wire w_390 = w_385[4];
  wire w_391 = w_385[5];
  wire w_392 = w_385[6];
  wire w_393 = w_385[7];
  wire w_394 = w_386 | w_387;
  wire w_397 = w_388 | w_389;
  wire w_400 = w_394 | w_397;
  wire w_405 = w_390 | w_391;
  wire w_408 = w_392 | w_393;
  wire w_411 = w_405 | w_408;
  wire v___s2_has_free = w_400 | w_411;
  wire [2:0] v___s2_free_idx = {((!w_400) & w_411), (w_400 ? {((!w_394) & w_397), (w_394 ? ((!w_386) & w_387) : ((!w_388) & w_389))} : {((!w_405) & w_408), (w_405 ? ((!w_390) & w_391) : ((!w_392) & w_393))})};
  wire w_421 = !v___s2_has_free;
  wire w_424 = w_421 ? 1'b1 : v___s2_found;
  wire w_426 = !w_424;
  wire v_branch_s4 = w_384 ? (w_426 ? 1'b1 : (w_421 ? 1'b0 : v___s2_found)) : v___s2_found;
  wire [7:0] v___s3_hits_1 = 8'd0;
  wire [7:0] w_524 = v_table__valid >> 1'b0;
  wire [7:0] w_530 = {v___s3_hits_1[7:1], ((w_524[0]) & (v_table__keys[15:0] == v__local0_k_r))};
  wire [7:0] w_532 = v_table__valid >> 1'b1;
  wire [7:0] w_539 = {w_530[7:2], ((w_532[0]) & (v_table__keys[31:16] == v__local0_k_r)), w_530[0]};
  wire [7:0] w_541 = v_table__valid >> 2'd2;
  wire [7:0] w_548 = {w_539[7:3], ((w_541[0]) & (v_table__keys[47:32] == v__local0_k_r)), w_539[1:0]};
  wire [7:0] w_550 = v_table__valid >> 2'd3;
  wire [7:0] w_557 = {w_548[7:4], ((w_550[0]) & (v_table__keys[63:48] == v__local0_k_r)), w_548[2:0]};
  wire [7:0] w_559 = v_table__valid >> 3'd4;
  wire [7:0] w_566 = {w_557[7:5], ((w_559[0]) & (v_table__keys[79:64] == v__local0_k_r)), w_557[3:0]};
  wire [7:0] w_568 = v_table__valid >> 3'd5;
  wire [7:0] w_575 = {w_566[7:6], ((w_568[0]) & (v_table__keys[95:80] == v__local0_k_r)), w_566[4:0]};
  wire [7:0] w_577 = v_table__valid >> 3'd6;
  wire [7:0] w_584 = {w_575[7], ((w_577[0]) & (v_table__keys[111:96] == v__local0_k_r)), w_575[5:0]};
  wire [7:0] w_586 = v_table__valid >> 3'd7;
  wire [7:0] w_592 = {((w_586[0]) & (v_table__keys[127:112] == v__local0_k_r)), w_584[6:0]};
  wire w_593 = w_592[0];
  wire w_594 = w_592[1];
  wire w_595 = w_592[2];
  wire w_596 = w_592[3];
  wire w_597 = w_592[4];
  wire w_598 = w_592[5];
  wire w_599 = w_592[6];
  wire w_600 = w_592[7];
  wire w_601 = w_593 | w_594;
  wire w_604 = w_595 | w_596;
  wire w_607 = w_601 | w_604;
  wire w_612 = w_597 | w_598;
  wire w_615 = w_599 | w_600;
  wire w_618 = w_612 | w_615;
  wire v___s3_found = w_607 | w_618;
  wire [2:0] v___s3_h_idx = {((!w_607) & w_618), (w_607 ? {((!w_601) & w_604), (w_601 ? ((!w_593) & w_594) : ((!w_595) & w_596))} : {((!w_612) & w_615), (w_612 ? ((!w_597) & w_598) : ((!w_599) & w_600))})};
  wire w_628 = !v___s3_found;
  wire w_632 = !w_628;
  wire v_branch_s7 = w_632 ? 1'b1 : (w_628 ? 1'b0 : 1'b0);
  wire v_rsp_take = (((((v_fire_s2 | v_fire_s3) | v_fire_s5) | v_fire_s6) | v_fire_s8) | v_fire_s9) | v_fire_s10;
  wire [33:0] w_679 = v_in_s10 ? 34'h200000000 : (v_in_s9 ? 34'h100000000 : (v_in_s8 ? 34'h200000000 : (v_in_s6 ? 34'h300000000 : (v_in_s5 ? 34'h200000000 : (v_in_s3 ? 34'h100000000 : {2'd0, v_v_r})))));
  reg [3:0] w_713;
  reg [3:0] w_719;

  always @* begin
    case (v_sel_s1)
      1'b1: w_713 = 4'd2;
      default: w_713 = 4'd3;
    endcase
  end

  always @* begin
    case (v_sel_s0)
      2'd0: w_719 = 4'd1;
      2'd1: w_719 = 4'd4;
      2'd2: w_719 = 4'd7;
      default: w_719 = 4'hA;
    endcase
  end

  assign req_rsalt = v_req_rsalt_q;
  assign rsp_wsalt = v_rsp_wsalt_q;
  assign rsp_data = {v_rsp_e1, v_rsp_e0};

  always @(posedge clk) begin
    if (!rst_n) begin
      v_table__valid <= 8'd0;
      v_table__keys <= 128'd0;
      v_table__vals <= 256'd0;
      v_state <= 4'd0;
      v_req_rsalt_q <= 2'd0;
      v_rsp_e0 <= 34'd0;
      v_rsp_e1 <= 34'd0;
      v_rsp_wsalt_q <= 2'd0;
      v__local0_k_r <= 16'd0;
      v_e_r <= 48'd0;
      v_k_r <= 16'd0;
      v_v_r <= 32'd0;
      v___s1_done <= 1'b0;
      v___s1_ret <= 33'd0;
      v___s1_hits <= 8'd0;
      v___s2_done <= 1'b0;
      v___s2_ret <= 1'b0;
      v___s2_hits <= 8'd0;
      v___s3_done <= 1'b0;
      v___s3_ret <= 1'b0;
      v___s3_hits <= 8'd0;
    end else begin
      v_table__valid <= (v_fire_s10 ? 8'd0 : (v_in_s7 ? (w_632 ? (v_table__valid & (~(({{7{1'b0}}, 1'b1}) << v___s3_h_idx))) : v_table__valid) : (v_in_s4 ? (w_384 ? (w_426 ? (v_table__valid | (({{7{1'b0}}, 1'b1}) << v___s2_free_idx)) : v_table__valid) : v_table__valid) : v_table__valid)));
      v_table__keys <= (v_in_s4 ? (w_384 ? (w_426 ? {((v___s2_free_idx == 3'd7) ? v___s2_key : v_table__keys[127:112]), ((v___s2_free_idx == 3'd6) ? v___s2_key : v_table__keys[111:96]), ((v___s2_free_idx == 3'd5) ? v___s2_key : v_table__keys[95:80]), ((v___s2_free_idx == 3'd4) ? v___s2_key : v_table__keys[79:64]), ((v___s2_free_idx == 3'd3) ? v___s2_key : v_table__keys[63:48]), ((v___s2_free_idx == 3'd2) ? v___s2_key : v_table__keys[47:32]), ((v___s2_free_idx == 3'd1) ? v___s2_key : v_table__keys[31:16]), ((v___s2_free_idx == 3'd0) ? v___s2_key : v_table__keys[15:0])} : v_table__keys) : v_table__keys) : v_table__keys);
      v_table__vals <= (v_in_s4 ? (w_384 ? (w_426 ? {((v___s2_free_idx == 3'd7) ? v___s2_val : w_383[255:224]), ((v___s2_free_idx == 3'd6) ? v___s2_val : w_383[223:192]), ((v___s2_free_idx == 3'd5) ? v___s2_val : w_383[191:160]), ((v___s2_free_idx == 3'd4) ? v___s2_val : w_383[159:128]), ((v___s2_free_idx == 3'd3) ? v___s2_val : w_383[127:96]), ((v___s2_free_idx == 3'd2) ? v___s2_val : w_383[95:64]), ((v___s2_free_idx == 3'd1) ? v___s2_val : w_383[63:32]), ((v___s2_free_idx == 3'd0) ? v___s2_val : w_383[31:0])} : w_383) : w_383) : v_table__vals);
      v_state <= (((((((((((v_fire_s0 | v_in_s1) | v_fire_s2) | v_fire_s3) | v_in_s4) | v_fire_s5) | v_fire_s6) | v_in_s7) | v_fire_s8) | v_fire_s9) | v_fire_s10) ? (v_fire_s0 ? w_719 : (v_in_s1 ? w_713 : (v_fire_s2 ? 4'd0 : (v_fire_s3 ? 4'd0 : (v_in_s4 ? (v_branch_s4 ? 4'd5 : 4'd6) : (v_fire_s5 ? 4'd0 : (v_fire_s6 ? 4'd0 : (v_in_s7 ? (v_branch_s7 ? 4'd8 : 4'd9) : (v_fire_s8 ? 4'd0 : (v_fire_s9 ? 4'd0 : (v_fire_s10 ? 4'd0 : 4'd0))))))))))) : v_state);
      v_req_rsalt_q <= (v_fire_s0 ? (v_req_rsalt_q ^ (v_req_ridx ? 2'd2 : 2'd1)) : v_req_rsalt_q);
      v_rsp_e0 <= ((v_rsp_take & (!v_rsp_widx)) ? w_679 : v_rsp_e0);
      v_rsp_e1 <= ((v_rsp_take & v_rsp_widx) ? w_679 : v_rsp_e1);
      v_rsp_wsalt_q <= (v_rsp_take ? (v_rsp_wsalt_q ^ (v_rsp_widx ? 2'd2 : 2'd1)) : v_rsp_wsalt_q);
      v__local0_k_r <= (v_fire_s0 ? v__local0_k : v__local0_k_r);
      v_e_r <= (v_fire_s0 ? v_req_item[47:0] : v_e_r);
      v_k_r <= (v_fire_s0 ? v_k : v_k_r);
      v_v_r <= (v_in_s1 ? v_v : v_v_r);
      v___s1_done <= (v_in_s1 ? (w_216 ? 1'b1 : v___s1_found) : v___s1_done);
      v___s1_ret <= (v_in_s1 ? v___st_expr_0 : v___s1_ret);
      v___s1_hits <= (v_in_s1 ? w_142 : v___s1_hits);
      v___s2_done <= (v_in_s4 ? (w_384 ? (w_426 ? 1'b1 : w_424) : v___s2_found) : v___s2_done);
      v___s2_ret <= (v_in_s4 ? v_branch_s4 : v___s2_ret);
      v___s2_hits <= (v_in_s4 ? w_312 : v___s2_hits);
      v___s3_done <= (v_in_s7 ? (w_632 ? 1'b1 : w_628) : v___s3_done);
      v___s3_ret <= (v_in_s7 ? v_branch_s7 : v___s3_ret);
      v___s3_hits <= (v_in_s7 ? w_592 : v___s3_hits);
    end
  end

endmodule

module cam_lookup_core (
    input         clk,
    input         rst_n,
    input  [1:0]  req_wsalt,
    output [1:0]  req_rsalt,
    input  [99:0] req_data,
    output [1:0]  rsp_wsalt,
    input  [1:0]  rsp_rsalt,
    output [67:0] rsp_data
);

  CamServer__u16__u32__8 u_CamServer__u16__u32__8 (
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

module cam_lookup (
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

  cam_lookup_core u_cam_lookup_core (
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
