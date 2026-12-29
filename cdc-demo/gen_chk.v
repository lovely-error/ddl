// GENERATED FILE -- DO NOT EDIT BY HAND
//
// Regenerate with: ddl build cdc-demo/gen_chk.ddl -o cdc-demo/gen_chk.v --bare-export gen,chk
//
// Verilog-2005. No `$clog2`, no width casts in expressions and no
// function calls: all three make GowinSynthesis exit with an empty log.

module gen (
    input         clk,
    input         rst_n,
    output [1:0]  o_wsalt,
    input  [1:0]  o_rsalt,
    output [31:0] o_data
);

  reg [15:0] v_n;
  reg v_state;
  reg [15:0] v_o_e0;
  reg [15:0] v_o_e1;
  reg [1:0] v_o_wsalt_q;

  wire v_o_full = v_o_wsalt_q == (~o_rsalt);
  wire v_o_widx = v_o_wsalt_q[0] ^ v_o_wsalt_q[1];
  wire v_in_s0 = v_state == 1'b0;
  wire v_fire_s0 = v_in_s0 & (!v_o_full);

  assign o_wsalt = v_o_wsalt_q;
  assign o_data = {v_o_e1, v_o_e0};

  always @(posedge clk) begin
    if (!rst_n) begin
      v_n <= 16'd0;
      v_state <= 1'b0;
      v_o_e0 <= 16'd0;
      v_o_e1 <= 16'd0;
      v_o_wsalt_q <= 2'd0;
    end else begin
      v_n <= (v_fire_s0 ? (v_n + 16'd1) : v_n);
      v_state <= (v_fire_s0 ? (v_fire_s0 ? 1'b0 : 1'b0) : v_state);
      v_o_e0 <= ((v_fire_s0 & (!v_o_widx)) ? v_n : v_o_e0);
      v_o_e1 <= ((v_fire_s0 & v_o_widx) ? v_n : v_o_e1);
      v_o_wsalt_q <= (v_fire_s0 ? (v_o_wsalt_q ^ (v_o_widx ? 2'd2 : 2'd1)) : v_o_wsalt_q);
    end
  end

endmodule

module chk (
    input         clk,
    input         rst_n,
    input  [1:0]  src_wsalt,
    output [1:0]  src_rsalt,
    input  [31:0] src_data,
    output [1:0]  dst_wsalt,
    input  [1:0]  dst_rsalt,
    output [31:0] dst_data
);

  reg v_state;
  reg [1:0] v_src_rsalt_q;
  reg [15:0] v_dst_e0;
  reg [15:0] v_dst_e1;
  reg [1:0] v_dst_wsalt_q;
  reg [15:0] v_v_r;

  wire v_src_empty = src_wsalt == v_src_rsalt_q;
  wire v_src_ridx = v_src_rsalt_q[0] ^ v_src_rsalt_q[1];
  wire [15:0] v_src_item = v_src_ridx ? src_data[31:16] : src_data[15:0];
  wire v_dst_full = v_dst_wsalt_q == (~dst_rsalt);
  wire v_dst_widx = v_dst_wsalt_q[0] ^ v_dst_wsalt_q[1];
  wire v_in_s0 = v_state == 1'b0;
  wire v_in_s1 = v_state == 1'b1;
  wire v_fire_s0 = v_in_s0 & (!v_src_empty);
  wire v_fire_s1 = v_in_s1 & (!v_dst_full);

  assign src_rsalt = v_src_rsalt_q;
  assign dst_wsalt = v_dst_wsalt_q;
  assign dst_data = {v_dst_e1, v_dst_e0};

  always @(posedge clk) begin
    if (!rst_n) begin
      v_state <= 1'b0;
      v_src_rsalt_q <= 2'd0;
      v_dst_e0 <= 16'd0;
      v_dst_e1 <= 16'd0;
      v_dst_wsalt_q <= 2'd0;
      v_v_r <= 16'd0;
    end else begin
      v_state <= ((v_fire_s0 | v_fire_s1) ? (v_fire_s0 ? 1'b1 : (v_fire_s1 ? 1'b0 : 1'b0)) : v_state);
      v_src_rsalt_q <= (v_fire_s0 ? (v_src_rsalt_q ^ (v_src_ridx ? 2'd2 : 2'd1)) : v_src_rsalt_q);
      v_dst_e0 <= ((v_fire_s1 & (!v_dst_widx)) ? v_v_r : v_dst_e0);
      v_dst_e1 <= ((v_fire_s1 & v_dst_widx) ? v_v_r : v_dst_e1);
      v_dst_wsalt_q <= (v_fire_s1 ? (v_dst_wsalt_q ^ (v_dst_widx ? 2'd2 : 2'd1)) : v_dst_wsalt_q);
      v_v_r <= (v_fire_s0 ? v_src_item : v_v_r);
    end
  end

endmodule
